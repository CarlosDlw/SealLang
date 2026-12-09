//! Module paths, `use` paths, and macro names.
//!
//! A path is resolved from its first segment: `root` names the current
//! package, a dependency alias names another package, an imported module alias
//! names the module it binds, and any other name is a module of the current
//! package. The remaining segments walk child modules. Names come from
//! [`HeaderFacts::exports`], which merges declarations and visible re-exports.

use seal_ast::MacroKind;
use seal_ide_db::{
    Db, DeclKey, DeclKind, Imported, ItemKey, MacroFacts, ModulePath, ModuleRef, Namespace,
    RootDatabase, Visibility,
};
use seal_vfs::{FileId, TextRange};

use crate::scopes::{self, FileImportTarget};
use crate::{
    Cancellable, CancellationToken, CompletionInsert, CompletionKind, CompletionLabelDetail,
    CompletionOrigin,
};

use super::context::{Cursor, CursorContext, PathContext, PathWanted, UseContext};
use super::ranking::{Bucket, Candidate, escape_snippet};
use super::scope::{kind_of, module_display, module_path, origin_of};

/// Adds the names a module path, a `use` path, or a macro name offers.
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    cursor: &Cursor<'_>,
    offset: u32,
    options: super::CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    cancel.check()?;
    match &cursor.context {
        CursorContext::Path(PathContext::Module { segments, wanted }) => {
            module_path_names(db, file, offset, segments, *wanted, push);
        }
        CursorContext::UsePath(context) => {
            use_path_names(db, file, context, push);
        }
        CursorContext::MacroName => {
            macro_names(db, file, options, MacroPosition::Invocation, push);
        }
        CursorContext::Expression(position) => macro_names(
            db,
            file,
            options,
            MacroPosition::Expression {
                statement_start: position.statement_start,
            },
            push,
        ),
        CursorContext::Type(_) => macro_names(db, file, options, MacroPosition::Type, push),
        CursorContext::Pattern(_) => macro_names(db, file, options, MacroPosition::Pattern, push),
        CursorContext::ItemPrefix(_) => macro_names(db, file, options, MacroPosition::Item, push),
        _ => {}
    }
    cancel.check()?;
    Ok(())
}

/// A module named by a path: the package that declares it and its path.
struct Resolved {
    package: usize,
    path: ModulePath,
}

/// Resolves the written segments to a module, when every segment names one.
fn resolve(
    db: &RootDatabase,
    file: FileId,
    offset: Option<u32>,
    segments: &[String],
) -> Option<Resolved> {
    let project = db.project()?;
    let current = project.package_of_file(file)?;
    let mut index = 0;
    let mut resolved = None;
    match segments.first().map(String::as_str) {
        None => return None,
        Some("root") => {
            index = 1;
            resolved = Some((current, ModulePath::root()));
        }
        Some(first) => {
            if let Some(dependency) = project.packages[current]
                .dependencies
                .iter()
                .find(|dependency| dependency.alias == first)
            {
                index = 1;
                resolved = Some((dependency.package, ModulePath::root()));
            } else if let Some(import) = scopes::file_imports(db, file)
                .and_then(|imports| imports.into_iter().find(|import| import.name == first))
            {
                if let FileImportTarget::Module { package, path } = import.target {
                    index = 1;
                    resolved = Some((package, module_path(db, &path)));
                }
            } else if offset
                .is_some_and(|offset| crate::macros::context(db, file, offset).is_some())
                && let Some(module) = macro_prelude_module(db, file, first)
            {
                index = 1;
                resolved = Some((module.package, module.path));
            }
        }
    }
    let (package, mut path) = resolved.unwrap_or((current, ModulePath::root()));
    let facts = db.package_facts(package)?;
    for segment in &segments[index..] {
        let candidate = path.child(db.symbols().intern(segment));
        let module = facts
            .modules()
            .iter()
            .find(|module| module.path == candidate)?;
        if package != current && !module.exposed {
            return None;
        }
        path = candidate;
    }
    Some(Resolved { package, path })
}

/// Returns the macro-prelude module named `name`, when the owner is a macro.
fn macro_prelude_module(db: &RootDatabase, file: FileId, name: &str) -> Option<ModuleRef> {
    let project = db.project()?;
    let package = project.package_of_file(file)?;
    let facts = db.package_facts(package)?;
    let prelude = facts.macro_prelude()?;
    let symbol = db.symbols().intern(name);
    let prelude_facts = db.package_facts(prelude.package)?;
    for export in prelude_facts.exports(&prelude.path) {
        if export.name != symbol || !export.visibility.is_public() {
            continue;
        }
        if let Imported::Module(module) = export.target {
            return Some(module);
        }
    }
    None
}

/// Resolves a written value path to the declaration it names.
///
/// The last segment is the name and every earlier segment must name a module.
/// A single-segment path is not handled here, because it depends on the local
/// scope; callers resolve it through the module scope and the imports.
pub(crate) fn resolve_value_path(
    db: &RootDatabase,
    file: FileId,
    offset: Option<u32>,
    segments: &[&str],
) -> Option<DeclKey> {
    let (last, module_segments) = segments.split_last()?;
    if module_segments.is_empty() {
        return None;
    }
    let module_segments: Vec<String> = module_segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect();
    let resolved = resolve(db, file, offset, &module_segments)?;
    let facts = db.package_facts(resolved.package)?;
    let project = db.project()?;
    let current = project.package_of_file(file)?;
    let current_facts = db.package_facts(current)?;
    let current_module = current_facts.file_module(file);
    let symbol = db.symbols().intern(last);
    for export in facts.exports(&resolved.path) {
        if export.name != symbol {
            continue;
        }
        let Imported::Item {
            namespace: Namespace::Value,
            key,
        } = export.target
        else {
            continue;
        };
        let same_package = resolved.package == current;
        let same_module = same_package && current_module == Some(&resolved.path);
        if !visible(export.visibility, same_package, same_module) {
            continue;
        }
        return Some(DeclKey::from_item(key));
    }
    None
}

/// Returns the identifiers of a qualified base ending at `base`.
///
/// The cursor context records only the last word of a `::` base. The source
/// still has the full path (`std::supermacro::Node::`), so the path is rebuilt
/// before resolving it through the module tree.
pub(crate) fn qualified_path(text: &str, base: TextRange) -> Option<Vec<String>> {
    let mut start = base.start as usize;
    let mut found = false;
    loop {
        let before = text.get(..start)?.trim_end();
        let Some(head) = before.strip_suffix("::") else {
            break;
        };
        let head = head.trim_end();
        let name_start = head
            .char_indices()
            .rev()
            .take_while(|(_, character)| seal_unicode::is_ident_continue(*character))
            .last()
            .map(|(index, _)| index)?;
        start = name_start;
        found = true;
    }
    if !found {
        return None;
    }
    let path = text.get(start..base.end as usize)?;
    Some(
        path.split("::")
            .map(|segment| segment.trim().to_owned())
            .collect(),
    )
}

/// Resolves a written type path to the type or trait declaration it names.
///
/// A single-segment path is handled by the caller's scope/prelude lookup. A
/// qualified base needs the module walk because the last word alone loses the
/// package and module it came from.
pub(crate) fn resolve_type_path(
    db: &RootDatabase,
    file: FileId,
    offset: Option<u32>,
    segments: &[&str],
) -> Option<DeclKey> {
    let (last, module_segments) = segments.split_last()?;
    if module_segments.is_empty() {
        return None;
    }
    let module_segments: Vec<String> = module_segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect();
    let resolved = resolve(db, file, offset, &module_segments)?;
    let facts = db.package_facts(resolved.package)?;
    let project = db.project()?;
    let current = project.package_of_file(file)?;
    let current_facts = db.package_facts(current)?;
    let current_module = current_facts.file_module(file);
    let symbol = db.symbols().intern(last);
    for export in facts.exports(&resolved.path) {
        if export.name != symbol {
            continue;
        }
        let Imported::Item { namespace, key } = export.target else {
            continue;
        };
        if !matches!(namespace, Namespace::Type | Namespace::Trait) {
            continue;
        }
        let same_package = resolved.package == current;
        let same_module = same_package && current_module == Some(&resolved.path);
        if !visible(export.visibility, same_package, same_module) {
            continue;
        }
        return Some(DeclKey::from_item(key));
    }
    None
}

/// Adds the children and exported names of the path's module.
fn module_path_names(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
    segments: &[String],
    wanted: PathWanted,
    push: &mut impl FnMut(Candidate),
) {
    let Some(resolved) = resolve(db, file, Some(offset), segments) else {
        return;
    };
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    add_children(db, current, &resolved, push);
    add_exports(db, file, current, &resolved, wanted.as_module_path(), push);
}

/// Adds the `use` names for the current component.
fn use_path_names(
    db: &RootDatabase,
    file: FileId,
    context: &UseContext,
    push: &mut impl FnMut(Candidate),
) {
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    match context {
        UseContext::Start => {
            for dependency in &project.packages[current].dependencies {
                push(module_candidate(
                    db,
                    current,
                    dependency.package,
                    &ModulePath::root(),
                    dependency.alias.clone(),
                ));
            }
            let root = ModulePath::root();
            push(module_candidate(
                db,
                current,
                current,
                &root,
                "root".to_owned(),
            ));
            let resolved = Resolved {
                package: current,
                path: root,
            };
            add_children(db, current, &resolved, push);
        }
        UseContext::Segments { prefix } | UseContext::Group { prefix } => {
            let Some(resolved) = resolve(db, file, None, prefix) else {
                return;
            };
            add_children(db, current, &resolved, push);
            add_exports(db, file, current, &resolved, PathWanted::ALL, push);
            if matches!(context, UseContext::Group { .. }) {
                push(
                    Candidate::new(
                        "*",
                        CompletionKind::Module,
                        Bucket::Import,
                        origin_of(db, current, resolved.package),
                    )
                    .with_detail("glob import")
                    .with_insert(CompletionInsert::Text("*".to_owned()))
                    .with_scope("use"),
                );
            }
        }
    }
}

/// Adds the child modules of `resolved`.
fn add_children(
    db: &RootDatabase,
    current: usize,
    resolved: &Resolved,
    push: &mut impl FnMut(Candidate),
) {
    let Some(facts) = db.package_facts(resolved.package) else {
        return;
    };
    for child in facts.children(&resolved.path) {
        if resolved.package != current && !child.exposed {
            continue;
        }
        let Some(name) = child.path.name() else {
            continue;
        };
        push(module_candidate(
            db,
            current,
            resolved.package,
            &child.path,
            db.symbol_name(name).to_owned(),
        ));
    }
}

/// Adds the exported names of `resolved` that `wanted` accepts.
fn add_exports(
    db: &RootDatabase,
    file: FileId,
    current: usize,
    resolved: &Resolved,
    wanted: PathWanted,
    push: &mut impl FnMut(Candidate),
) {
    let Some(facts) = db.package_facts(resolved.package) else {
        return;
    };
    let current_module = db
        .package_facts(current)
        .and_then(|facts| facts.file_module(file).cloned());
    let description = module_display(db, &resolved.path);
    let origin = origin_of(db, current, resolved.package);
    let bucket = if resolved.package == current {
        Bucket::Module
    } else {
        Bucket::Import
    };
    for export in facts.exports(&resolved.path) {
        if !visible(
            export.visibility,
            resolved.package == current,
            current_module.as_ref() == Some(&resolved.path),
        ) {
            continue;
        }
        let label = db.symbol_name(export.name).to_owned();
        match &export.target {
            Imported::Module(module) => {
                push(module_candidate(
                    db,
                    current,
                    module.package,
                    &module.path,
                    label,
                ));
            }
            Imported::Item { namespace, key } => {
                if !accepts(wanted, *namespace, false) {
                    continue;
                }
                let Some(declaration) = facts.declaration(*key) else {
                    continue;
                };
                push(
                    Candidate::new(label, kind_of(declaration.kind), bucket, origin)
                        .with_key(DeclKey::from_item(*key))
                        .with_scope(format!("path:{description}")),
                );
            }
            Imported::Variant { enum_key, variant } => {
                if !accepts(wanted, Namespace::Value, true) {
                    continue;
                }
                let mut candidate =
                    Candidate::new(label, CompletionKind::Variant, Bucket::Variant, origin)
                        .with_detail(format!(
                            "{}::{}",
                            db.symbol_name(enum_key.name),
                            db.symbol_name(*variant)
                        ))
                        .with_scope(format!("path:{description}"));
                let key = DeclKey::from_item(*enum_key);
                if let Some(variant_key) =
                    crate::hover::variant_key_in(db, &key, db.symbol_name(*variant))
                {
                    candidate = candidate.with_key(variant_key);
                }
                push(candidate);
            }
        }
    }
}

/// Returns whether a name declared with `visibility` is reachable here.
///
/// A private declaration is only reachable from its own module, an internal one
/// from its own package, and a public one from anywhere.
fn visible(visibility: Visibility, same_package: bool, same_module: bool) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::Internal => same_package,
        Visibility::Private => same_package && same_module,
    }
}

/// Returns whether `wanted` accepts a name in `namespace`.
fn accepts(wanted: PathWanted, namespace: Namespace, variant: bool) -> bool {
    if wanted.variants_only {
        return variant;
    }
    match namespace {
        Namespace::Value => wanted.values,
        Namespace::Type | Namespace::Trait => wanted.types,
        Namespace::Macro => wanted.macros,
    }
}

/// The position a macro must produce to be offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MacroPosition {
    /// The name after an existing `!`, where the delimiter is already typed.
    Invocation,
    /// A value position.
    Expression {
        /// Whether the expression starts a statement.
        statement_start: bool,
    },
    /// A type annotation, return type, or generic argument.
    Type,
    /// A pattern.
    Pattern,
    /// The start of an item.
    Item,
}

impl MacroPosition {
    /// Returns whether a macro that produces `kind` is legal here.
    fn accepts(self, kind: MacroKind) -> bool {
        match self {
            Self::Invocation => true,
            Self::Expression { statement_start } => {
                kind == MacroKind::Expr || (statement_start && kind == MacroKind::Stmt)
            }
            Self::Type => kind == MacroKind::Ty,
            Self::Pattern => kind == MacroKind::Pat,
            Self::Item => kind == MacroKind::Item,
        }
    }
}

/// Adds the macros visible at the cursor that produce the caret's position.
fn macro_names(
    db: &RootDatabase,
    file: FileId,
    options: super::CompletionOptions,
    position: MacroPosition,
    push: &mut impl FnMut(Candidate),
) {
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    let Some(facts) = db.package_facts(current) else {
        return;
    };
    let Some(module) = facts.file_module(file) else {
        return;
    };
    let description = module_display(db, module);
    if let Some(scope) = facts.scope(module) {
        for (namespace, name, declaration) in scope.declarations() {
            if namespace == Namespace::Macro {
                if !macro_matches(declaration.macro_kind, position) {
                    continue;
                }
                push(macro_candidate(
                    db.symbol_name(name).to_owned(),
                    position,
                    options,
                    Bucket::Module,
                    crate::completion::scope::origin_of_file(db, file, declaration.key.file),
                    Some(description.clone()),
                    Some(DeclKey::from_item(declaration.key)),
                ));
                continue;
            }
            if namespace != Namespace::Value {
                continue;
            }
            let Some(macro_facts) = facts.macro_facts(declaration.key) else {
                continue;
            };
            if macro_facts.form != "bang" || !supermacro_matches(macro_facts, position) {
                continue;
            }
            push(supermacro_candidate(
                db.symbol_name(name).to_owned(),
                macro_facts,
                position,
                options,
                Bucket::Module,
                crate::completion::scope::origin_of_file(db, file, declaration.key.file),
                Some(description.clone()),
                Some(DeclKey::from_item(declaration.key)),
            ));
        }
    }
    if let Some(imports) = scopes::file_imports(db, file) {
        for import in imports {
            let FileImportTarget::Item { namespace, key } = import.target else {
                continue;
            };
            if namespace == Namespace::Macro {
                if macro_matches(macro_kind_of_import(db, key), position) {
                    push(macro_candidate(
                        import.name,
                        position,
                        options,
                        Bucket::Import,
                        crate::completion::scope::origin_of_file(db, file, key.file),
                        None,
                        Some(key),
                    ));
                }
                continue;
            }
            if namespace != Namespace::Value {
                continue;
            }
            let Some(macro_facts) = bang_macro_facts(db, key) else {
                continue;
            };
            if !supermacro_matches(&macro_facts, position) {
                continue;
            }
            push(supermacro_candidate(
                import.name,
                &macro_facts,
                position,
                options,
                Bucket::Import,
                crate::completion::scope::origin_of_file(db, file, key.file),
                None,
                Some(key),
            ));
        }
    }
    let Some(prelude) = &project.packages[current].prelude else {
        return;
    };
    let Some(prelude_facts) = db.package_facts(prelude.package) else {
        return;
    };
    let prelude_module = module_path(db, &prelude.module);
    for export in prelude_facts.exports(&prelude_module) {
        if !export.visibility.is_public() {
            continue;
        }
        let Imported::Item { namespace, key } = export.target else {
            continue;
        };
        if namespace == Namespace::Macro {
            if macro_matches(macro_kind_of_item(db, key), position) {
                push(macro_candidate(
                    db.symbol_name(export.name).to_owned(),
                    position,
                    options,
                    Bucket::Prelude,
                    origin_of(db, current, prelude.package),
                    Some("macro".to_owned()),
                    Some(DeclKey::from_item(key)),
                ));
            }
            continue;
        }
        if namespace != Namespace::Value {
            continue;
        }
        let Some(macro_facts) = prelude_facts.macro_facts(key) else {
            continue;
        };
        if macro_facts.form != "bang" || !supermacro_matches(macro_facts, position) {
            continue;
        }
        push(supermacro_candidate(
            db.symbol_name(export.name).to_owned(),
            macro_facts,
            position,
            options,
            Bucket::Prelude,
            origin_of(db, current, prelude.package),
            Some("macro".to_owned()),
            Some(DeclKey::from_item(key)),
        ));
    }
}

/// Returns the macro facts of a `!` supermacro declaration.
///
/// The declaration lives in the value namespace, so its package is resolved
/// from the file that owns it. Only header facts are read: a completion must
/// never lower a package's bodies.
fn bang_macro_facts(db: &RootDatabase, key: DeclKey) -> Option<MacroFacts> {
    let item = key.item_key()?;
    let package = db.project()?.package_of_file(key.file)?;
    let header = db.package_facts(package)?;
    let facts = header.macro_facts(item)?;
    (facts.form == "bang").then(|| facts.clone())
}

/// Returns whether a supermacro's declared mode is legal at `position`.
fn supermacro_matches(facts: &seal_ide_db::MacroFacts, position: MacroPosition) -> bool {
    match position {
        MacroPosition::Invocation => true,
        MacroPosition::Expression { statement_start } => {
            facts.mode.as_deref() == Some("Expr")
                || (statement_start && facts.mode.as_deref() == Some("Stmt"))
        }
        MacroPosition::Type => facts.mode.as_deref() == Some("Ty"),
        MacroPosition::Pattern => facts.mode.as_deref() == Some("Pat"),
        MacroPosition::Item => matches!(facts.mode.as_deref(), Some("Item" | "Items")),
    }
}

/// Builds the candidate for a supermacro at a bang position.
#[allow(clippy::too_many_arguments)]
fn supermacro_candidate(
    label: String,
    facts: &seal_ide_db::MacroFacts,
    position: MacroPosition,
    options: super::CompletionOptions,
    bucket: Bucket,
    origin: CompletionOrigin,
    description: Option<String>,
    key: Option<DeclKey>,
) -> Candidate {
    let mut candidate = macro_candidate(label, position, options, bucket, origin, description, key);
    let detail = match facts.mode.as_deref() {
        Some(mode) => format!("supermacro · {} · {mode}", facts.form),
        None => format!("supermacro · {}", facts.form),
    };
    candidate = candidate
        .with_detail(detail.clone())
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(detail),
        });
    candidate
}

/// Returns whether a declaration is a macro that produces `position`.
///
/// A declaration whose kind is unavailable is still offered after an existing
/// `!`, where the invocation itself proves the position.
fn macro_matches(kind: Option<MacroKind>, position: MacroPosition) -> bool {
    match kind {
        Some(kind) => position.accepts(kind),
        None => position == MacroPosition::Invocation,
    }
}

/// Returns the macro kind of an item from the facts of the package that
/// declares it.
///
/// Header facts carry the kind; reading them never builds a semantic snapshot.
/// A re-export in another package names the target's key, so the lookup starts
/// from the key's own file instead of the exporting package.
fn macro_kind_of_item(db: &RootDatabase, key: ItemKey) -> Option<MacroKind> {
    let package = db.project()?.package_of_file(key.file)?;
    let facts = db.package_facts(package)?;
    facts.declaration(key)?.macro_kind
}

/// Returns the macro kind of an imported declaration.
fn macro_kind_of_import(db: &RootDatabase, key: DeclKey) -> Option<MacroKind> {
    let DeclKind::Item(kind) = key.kind else {
        return None;
    };
    macro_kind_of_item(
        db,
        ItemKey {
            file: key.file,
            kind,
            name: key.name,
            ordinal: key.ordinal,
        },
    )
}

/// Builds the candidate for a macro in `position`.
fn macro_candidate(
    label: String,
    position: MacroPosition,
    options: super::CompletionOptions,
    bucket: Bucket,
    origin: CompletionOrigin,
    description: Option<String>,
    key: Option<DeclKey>,
) -> Candidate {
    let insert = match position {
        MacroPosition::Invocation => CompletionInsert::Text(label.clone()),
        _ if options.snippets => {
            CompletionInsert::Snippet(format!("{}!($0)", escape_snippet(&label)))
        }
        _ => CompletionInsert::Text(format!("{label}!")),
    };
    let mut candidate = Candidate::new(label, CompletionKind::Macro, bucket, origin)
        .with_insert(insert)
        .with_scope("macro");
    if let Some(key) = key {
        candidate = candidate.with_key(key);
    }
    if let Some(description) = description {
        candidate = candidate.with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(description),
        });
    }
    candidate
}

/// Builds the candidate for a module.
fn module_candidate(
    db: &RootDatabase,
    current: usize,
    package: usize,
    path: &ModulePath,
    label: String,
) -> Candidate {
    let description = module_display(db, path);
    Candidate::new(
        label,
        CompletionKind::Module,
        if package == current {
            Bucket::Module
        } else {
            Bucket::Import
        },
        origin_of(db, current, package),
    )
    .with_detail(description.clone())
    .with_label_detail(CompletionLabelDetail {
        detail: None,
        description: Some(description.clone()),
    })
    .with_scope(format!("module:{description}"))
}
