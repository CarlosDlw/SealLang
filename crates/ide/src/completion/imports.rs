//! Auto-import candidates and their insertion edits (D-C9).
//!
//! The scan walks the loaded project packages, not a workspace index: the
//! current package and the direct dependencies it may name by alias. A name
//! already bound in scope never produces an edit. The chosen path is the
//! shortest one, and the lexicographically smallest among equals.

use std::collections::{BTreeMap, HashSet, VecDeque};

use seal_ast::ItemKind;
use seal_ide_db::{DefKind, Imported, ItemKey, ModulePath, Namespace, RootDatabase, Visibility};
use seal_vfs::FileId;

use crate::{
    Cancellable, CancellationToken, CompletionKind, CompletionLabelDetail, CompletionOrigin,
    CompletionTextEdit,
};

use super::CompletionOptions;
use super::context::{Cursor, CursorContext};
use super::ranking::{Bucket, Candidate};
use super::scope::{kind_of, module_display, origin_of};

/// The maximum number of exported names one auto-import scan visits.
pub(crate) const AUTO_IMPORT_SCAN_LIMIT: usize = 10_000;

/// Adds auto-import candidates for names that are not bound at the cursor.
///
/// Returns `true` when the scan stopped at [`AUTO_IMPORT_SCAN_LIMIT`]; the
/// caller then marks the result incomplete because more names exist.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    cursor: &Cursor<'_>,
    options: CompletionOptions,
    bound: &HashSet<String>,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<bool> {
    if !options.auto_import || cursor.prefix.is_empty() {
        return Ok(false);
    }
    let wanted = match &cursor.context {
        CursorContext::Expression(_) => Wanted {
            values: true,
            types: true,
        },
        CursorContext::Type(_) => Wanted {
            values: false,
            types: true,
        },
        _ => return Ok(false),
    };
    let Some(project) = db.project() else {
        return Ok(false);
    };
    let Some(current) = db.package_of(file) else {
        return Ok(false);
    };
    let Some(current_facts) = db.package_facts(current) else {
        return Ok(false);
    };
    let Some(current_module) = current_facts.file_module(file).cloned() else {
        return Ok(false);
    };
    let prelude_package = project.packages[current]
        .prelude
        .as_ref()
        .map(|prelude| prelude.package);
    let aliases: BTreeMap<usize, String> = project.packages[current]
        .dependencies
        .iter()
        .filter(|dependency| Some(dependency.package) != prelude_package)
        .map(|dependency| (dependency.package, dependency.alias.clone()))
        .collect();
    let insertion = insertion_edit(parse, text);

    let mut chosen: BTreeMap<(String, CompletionKind), Chosen> = BTreeMap::new();
    let mut capped = false;
    let mut visited = 0usize;
    let mut queue: VecDeque<ScanNode> = VecDeque::new();
    queue.push_back(ScanNode {
        package: current,
        path: ModulePath::root(),
        prefix: String::new(),
    });
    for (package, alias) in &aliases {
        queue.push_back(ScanNode {
            package: *package,
            path: ModulePath::root(),
            prefix: alias.clone(),
        });
    }
    let mut seen_modules: HashSet<(usize, String, String)> = HashSet::new();
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        let Some(facts) = db.package_facts(node.package) else {
            continue;
        };
        let same_package = node.package == current;
        let module_key = (
            node.package,
            module_display(db, &node.path),
            node.prefix.clone(),
        );
        if !seen_modules.insert(module_key) {
            continue;
        }
        if !same_package
            && !node.path.is_root()
            && !facts
                .modules()
                .iter()
                .any(|module| module.path == node.path && module.exposed)
        {
            continue;
        }
        let import_module = node.prefix.clone();
        for export in facts.exports(&node.path) {
            if visited >= AUTO_IMPORT_SCAN_LIMIT {
                capped = true;
                break;
            }
            visited += 1;
            if !reachable(
                export.visibility,
                same_package,
                Some(&current_module),
                &node.path,
            ) {
                continue;
            }
            let name = db.symbol_name(export.name).to_owned();
            if name == "*" {
                continue;
            }
            if let Imported::Module(module) = &export.target {
                let Some(target_facts) = db.package_facts(module.package) else {
                    continue;
                };
                let exposed = module.path.is_root()
                    || target_facts.modules().iter().any(|entry| {
                        entry.path == module.path && (module.package == current || entry.exposed)
                    });
                if !exposed {
                    continue;
                }
                queue.push_back(ScanNode {
                    package: module.package,
                    path: module.path.clone(),
                    prefix: join_prefix(&import_module, &name),
                });
                continue;
            }
            if bound.contains(&name) {
                continue;
            }
            match &export.target {
                Imported::Item { namespace, key } => {
                    let Some(kind) = item_kind(db, *key) else {
                        continue;
                    };
                    if !wanted.accepts(*namespace) {
                        continue;
                    }
                    let import_path = join_prefix(&import_module, &name);
                    let candidate = Candidate::new(
                        name.clone(),
                        kind_of(kind),
                        Bucket::AutoImport,
                        origin_of_key(db, current, *key),
                    )
                    .with_key(seal_ide_db::DeclKey::from_item(*key))
                    .with_label_detail(CompletionLabelDetail {
                        detail: None,
                        description: None,
                    })
                    .with_additional_edit(CompletionTextEdit {
                        range: insertion.range,
                        text: insertion.text(&import_path),
                    })
                    .with_scope(format!("auto-import:{import_path}"));
                    let mut candidate = candidate;
                    candidate.filter_text = import_path.clone();
                    choose(&mut chosen, candidate, &import_path);
                    if kind == DefKind::Enum && wanted.values {
                        variants(
                            db,
                            *key,
                            &name,
                            &import_module,
                            current,
                            bound,
                            &insertion,
                            &mut chosen,
                        );
                    }
                }
                Imported::Variant { enum_key, variant } => {
                    if !wanted.values {
                        continue;
                    }
                    let enum_name = db.symbol_name(enum_key.name).to_owned();
                    if bound.contains(&enum_name) {
                        continue;
                    }
                    let Some(kind) = item_kind(db, *enum_key) else {
                        continue;
                    };
                    if kind != DefKind::Enum {
                        continue;
                    }
                    let name = db.symbol_name(*variant).to_owned();
                    let import_path = join_prefix(&import_module, &name);
                    let candidate = Candidate::new(
                        name.clone(),
                        CompletionKind::Variant,
                        Bucket::AutoImport,
                        origin_of_key(db, current, *enum_key),
                    )
                    .with_insert(crate::CompletionInsert::Text(format!(
                        "{enum_name}::{name}"
                    )))
                    .with_detail(format!("variant of {enum_name}"))
                    .with_label_detail(CompletionLabelDetail {
                        detail: None,
                        description: None,
                    })
                    .with_additional_edit(CompletionTextEdit {
                        range: insertion.range,
                        text: insertion.text(&import_path),
                    })
                    .with_scope(format!("auto-import:{import_path}"));
                    let mut candidate = candidate;
                    candidate.filter_text = import_path.clone();
                    choose(&mut chosen, candidate, &import_path);
                }
                Imported::Module(_) => {}
            }
            if capped {
                break;
            }
        }
        if capped {
            break;
        }
        for module in facts.modules() {
            if module.path.segments().len() != node.path.segments().len() + 1
                || !module.path.starts_with(&node.path)
            {
                continue;
            }
            if !same_package && !module.exposed {
                continue;
            }
            let Some(segment) = module.path.segments().last() else {
                continue;
            };
            let name = db.symbol_name(*segment);
            queue.push_back(ScanNode {
                package: node.package,
                path: module.path.clone(),
                prefix: join_prefix(&import_module, name),
            });
        }
    }
    for ((_, _), chosen) in chosen {
        push(chosen.candidate);
    }
    cancel.check()?;
    Ok(capped)
}

/// The namespaces one context accepts.
#[derive(Clone, Copy)]
struct Wanted {
    values: bool,
    types: bool,
}

impl Wanted {
    /// Returns whether a name in `namespace` belongs to this position.
    ///
    /// A macro is never imported by a plain name: it is invoked with a bang,
    /// which the macro collector offers. An import edit added here would bind a
    /// name the caret cannot use.
    fn accepts(self, namespace: Namespace) -> bool {
        match namespace {
            Namespace::Value => self.values,
            Namespace::Type | Namespace::Trait => self.types,
            Namespace::Macro => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Wanted;
    use seal_ide_db::Namespace;

    #[test]
    fn a_macro_is_never_an_auto_import_name() {
        let expression = Wanted {
            values: true,
            types: true,
        };
        assert!(expression.accepts(Namespace::Value));
        assert!(expression.accepts(Namespace::Type));
        assert!(!expression.accepts(Namespace::Macro));
    }
}

/// The best path seen for one `(name, kind)`.
struct Chosen {
    path_len: usize,
    path: String,
    candidate: Candidate,
}

/// Keeps the candidate with the shortest import path, then the smallest path.
fn choose(
    chosen: &mut BTreeMap<(String, CompletionKind), Chosen>,
    candidate: Candidate,
    path: &str,
) {
    let key = (candidate.label.clone(), candidate.kind);
    let path_len = path.matches("::").count();
    let replace = chosen.get(&key).is_none_or(|current| {
        path_len < current.path_len
            || (path_len == current.path_len && path < current.path.as_str())
    });
    if replace {
        chosen.insert(
            key,
            Chosen {
                path_len,
                path: path.to_owned(),
                candidate,
            },
        );
    }
}

/// Adds the variants of an imported enum as auto-import candidates.
#[allow(clippy::too_many_arguments)]
fn variants(
    db: &RootDatabase,
    enum_key: ItemKey,
    enum_name: &str,
    import_module: &str,
    current: usize,
    bound: &HashSet<String>,
    insertion: &Insertion,
    chosen: &mut BTreeMap<(String, CompletionKind), Chosen>,
) {
    let key = seal_ide_db::DeclKey::from_item(enum_key);
    let Some(names) = crate::hover::enum_variant_names(db, &key) else {
        return;
    };
    for name in names {
        if bound.contains(&name) {
            continue;
        }
        let variant_key = crate::hover::variant_key_in(db, &key, &name);
        let import_path = format!("{import_module}::{name}");
        let mut candidate = Candidate::new(
            name.clone(),
            CompletionKind::Variant,
            Bucket::AutoImport,
            origin_of_key(db, current, enum_key),
        )
        .with_insert(crate::CompletionInsert::Text(format!(
            "{enum_name}::{name}"
        )))
        .with_detail(format!("variant of {enum_name}"))
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: None,
        })
        .with_additional_edit(CompletionTextEdit {
            range: insertion.range,
            text: insertion.text(&import_path),
        })
        .with_scope(format!("auto-import:{import_path}"));
        if let Some(variant_key) = variant_key {
            candidate = candidate.with_key(variant_key);
        }
        candidate.filter_text = format!("{import_module}::{name}");
        choose(chosen, candidate, &import_path);
    }
}

/// Returns the kind of an item from the facts of the package that owns it.
fn item_kind(db: &RootDatabase, key: ItemKey) -> Option<DefKind> {
    let package = db.package_of(key.file)?;
    let facts = db.package_facts(package)?;
    facts.declaration(key).map(|declaration| declaration.kind)
}

/// Returns where an item's package ranks.
fn origin_of_key(db: &RootDatabase, current: usize, key: ItemKey) -> CompletionOrigin {
    db.package_of(key.file)
        .map_or(CompletionOrigin::Workspace, |package| {
            origin_of(db, current, package)
        })
}

/// One module reached by the auto-import scan and its import path prefix.
struct ScanNode {
    package: usize,
    path: ModulePath,
    prefix: String,
}

/// Joins a module import prefix and one segment.
fn join_prefix(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}::{name}")
    }
}

/// Returns whether a name with `visibility` is reachable from the cursor.
fn reachable(
    visibility: Visibility,
    same_package: bool,
    current_module: Option<&ModulePath>,
    owner_module: &ModulePath,
) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::Internal => same_package,
        Visibility::Private => {
            same_package && current_module.is_some_and(|module| module.starts_with(owner_module))
        }
    }
}

/// Where an import is inserted, and how.
#[derive(Clone, Debug)]
struct Insertion {
    range: seal_vfs::TextRange,
    newline: &'static str,
    after: bool,
}

impl Insertion {
    /// Returns the edit text for one import path.
    fn text(&self, path: &str) -> String {
        if self.after {
            format!("{}use {path};", self.newline)
        } else {
            format!("use {path};{}", self.newline)
        }
    }
}

/// Computes the insertion slot after the last import or module declaration.
fn insertion_edit(parse: &seal_ide_db::Parse, text: &str) -> Insertion {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut last_use = None;
    let mut module = None;
    for id in parse.ast.program().items() {
        let item = parse.ast.item(*id);
        match &item.kind {
            ItemKind::Use(_) => last_use = Some(item.span.hi().to_u32()),
            ItemKind::Module(_) => module = Some(item.span.hi().to_u32()),
            _ => {}
        }
    }
    if let Some(position) = last_use.or(module) {
        return Insertion {
            range: seal_vfs::TextRange::new(position, position),
            newline,
            after: true,
        };
    }
    Insertion {
        range: seal_vfs::TextRange::new(0, 0),
        newline,
        after: false,
    }
}
