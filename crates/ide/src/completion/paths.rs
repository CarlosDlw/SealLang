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
///
/// The first segment is a top-level module, a module re-exported at the
/// package root, a file-imported module alias, a dependency alias, or a module
/// of the macro prelude. Every later segment follows either a child module or
/// a module re-export, so a facade such as `std::cmp` reaches `core::cmp`.
fn resolve(
    db: &RootDatabase,
    file: FileId,
    offset: Option<u32>,
    segments: &[String],
) -> Option<Resolved> {
    let project = db.project()?;
    let current = db.package_of(file)?;
    let current_module = db
        .package_facts(current)
        .and_then(|facts| facts.file_module(file).cloned());
    let first = segments.first()?;
    let (mut package, mut path, index) = if first == "root" {
        (current, ModulePath::root(), 1)
    } else if let Some(resolved) = module_named(
        db,
        current,
        &ModulePath::root(),
        first,
        current,
        current_module.as_ref(),
    ) {
        (resolved.package, resolved.path, 1)
    } else if let Some(module) = imported_module(db, file, first, false) {
        (module.package, module.path, 1)
    } else if let Some(module) = imported_module(db, file, first, true) {
        (module.package, module.path, 1)
    } else if let Some(dependency) = project.packages[current]
        .dependencies
        .iter()
        .find(|dependency| dependency.alias == *first)
    {
        (dependency.package, ModulePath::root(), 1)
    } else if offset.is_some_and(|offset| crate::macros::context(db, file, offset).is_some())
        && let Some(module) = macro_prelude_module(db, file, first)
    {
        (module.package, module.path, 1)
    } else {
        return None;
    };
    for segment in &segments[index..] {
        let next = module_named(
            db,
            package,
            &path,
            segment,
            current,
            current_module.as_ref(),
        )?;
        package = next.package;
        path = next.path;
    }
    Some(Resolved { package, path })
}

/// Returns a module imported by `file` under `name`.
///
/// Explicit module imports are checked before glob imports by the caller. The
/// target must still be part of the package's module tree.
fn imported_module(db: &RootDatabase, file: FileId, name: &str, glob: bool) -> Option<ModuleRef> {
    let imports = if glob {
        scopes::file_glob_imports(db, file)?
    } else {
        scopes::file_imports(db, file)?
    };
    for import in imports {
        if import.name != name {
            continue;
        }
        if let FileImportTarget::Module { package, path } = import.target {
            let path = module_path(db, &path);
            let module = db.package_facts(package)?;
            if module.modules().iter().any(|entry| entry.path == path) {
                return Some(ModuleRef { package, path });
            }
        }
    }
    None
}

/// Resolves one child or re-exported module named `name` under `parent`.
fn module_named(
    db: &RootDatabase,
    package: usize,
    parent: &ModulePath,
    name: &str,
    current: usize,
    current_module: Option<&ModulePath>,
) -> Option<Resolved> {
    let facts = db.package_facts(package)?;
    let symbol = db.symbols().intern(name);
    let candidate = parent.child(symbol);
    if let Some(module) = facts
        .modules()
        .iter()
        .find(|module| module.path == candidate)
    {
        if package != current && !module.exposed {
            return None;
        }
        return Some(Resolved {
            package,
            path: candidate,
        });
    }
    if package != current && !module_exposed(&facts, parent) {
        return None;
    }
    for export in facts.exports(parent) {
        if export.name != symbol {
            continue;
        }
        if !export_visible(export.visibility, package, parent, current, current_module) {
            continue;
        }
        if let Imported::Module(module) = export.target {
            let target_facts = db.package_facts(module.package)?;
            let Some(target) = target_facts
                .modules()
                .iter()
                .find(|entry| entry.path == module.path)
            else {
                continue;
            };
            if module.package != current && !target.exposed {
                continue;
            }
            return Some(Resolved {
                package: module.package,
                path: module.path,
            });
        }
    }
    None
}

/// Returns whether `module` is part of its package's exposed API.
fn module_exposed(facts: &seal_ide_db::HeaderFacts, module: &ModulePath) -> bool {
    facts
        .modules()
        .iter()
        .find(|entry| entry.path == *module)
        .is_some_and(|entry| entry.exposed)
}

/// Returns whether an export declared in `owner` is visible from the file.
fn export_visible(
    visibility: Visibility,
    owner_package: usize,
    owner_module: &ModulePath,
    current: usize,
    current_module: Option<&ModulePath>,
) -> bool {
    if owner_package != current {
        return visibility.is_public();
    }
    match visibility {
        Visibility::Public | Visibility::Internal => true,
        Visibility::Private => {
            current_module.is_some_and(|module| module.starts_with(owner_module))
        }
    }
}

/// Returns the macro-prelude module named `name`, when the owner is a macro.
fn macro_prelude_module(db: &RootDatabase, file: FileId, name: &str) -> Option<ModuleRef> {
    let package = db.package_of(file)?;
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
    let current = db.package_of(file)?;
    let current_facts = db.package_facts(current)?;
    let current_module = current_facts.file_module(file);
    if resolved.package != current && !module_exposed(&facts, &resolved.path) {
        return None;
    }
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
        if !export_visible(
            export.visibility,
            resolved.package,
            &resolved.path,
            current,
            current_module,
        ) {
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
    let current = db.package_of(file)?;
    let current_facts = db.package_facts(current)?;
    let current_module = current_facts.file_module(file);
    if resolved.package != current && !module_exposed(&facts, &resolved.path) {
        return None;
    }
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
        if !export_visible(
            export.visibility,
            resolved.package,
            &resolved.path,
            current,
            current_module,
        ) {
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
    let Some(current) = db.package_of(file) else {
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
    let Some(current) = db.package_of(file) else {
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
            add_module_exports(db, file, current, &resolved, push);
        }
        UseContext::Segments { prefix } | UseContext::Group { prefix } => {
            if let Some(resolved) = resolve(db, file, None, prefix) {
                add_children(db, current, &resolved, push);
                add_exports(db, file, current, &resolved, PathWanted::ALL, push);
            } else if let Some(enum_key) = resolve_type_prefix(db, file, None, prefix)
                && let Some(item) = crate::facts::item_facts(db, &enum_key)
                && item.kind == seal_ide_db::DefKind::Enum
            {
                add_variants(db, file, &item, push);
            } else {
                return;
            }
            if matches!(context, UseContext::Group { .. }) {
                push(
                    Candidate::new(
                        "*",
                        CompletionKind::Module,
                        Bucket::Import,
                        origin_of(db, current, current),
                    )
                    .with_detail("glob import")
                    .with_insert(CompletionInsert::Text("*".to_owned()))
                    .with_scope("use"),
                );
            }
        }
    }
}

/// Resolves a written path to a type or trait declaration.
///
/// A single segment uses the file scope; a qualified path resolves its module
/// prefix and reads the export table of the final module.
fn resolve_type_prefix(
    db: &RootDatabase,
    file: FileId,
    offset: Option<u32>,
    segments: &[String],
) -> Option<DeclKey> {
    if segments.is_empty() {
        return None;
    }
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    if segments.len() > 1 {
        if let Some(key) = resolve_type_path(db, file, offset, &segments) {
            return Some(key);
        }
    }
    let last = segments.last()?;
    match offset {
        Some(offset) => {
            super::members::resolve_named_item_at(db, file, last, Namespace::Type, offset).or_else(
                || super::members::resolve_named_item_at(db, file, last, Namespace::Trait, offset),
            )
        }
        None => super::members::resolve_named_item(db, file, last, Namespace::Type)
            .or_else(|| super::members::resolve_named_item(db, file, last, Namespace::Trait)),
    }
}

/// Adds an enum's variants as importable names.
fn add_variants(
    db: &RootDatabase,
    file: FileId,
    item: &seal_ide_db::ItemFacts,
    push: &mut impl FnMut(Candidate),
) {
    let origin = super::scope::origin_of_file(db, file, item.key.file);
    for member in &item.members {
        if member.kind != seal_ide_db::MemberKind::Variant {
            continue;
        }
        push(
            Candidate::new(
                member.name.clone(),
                CompletionKind::Variant,
                Bucket::Variant,
                origin,
            )
            .with_detail(format!("{}::{}", item.name, member.name))
            .with_key(member.key)
            .with_scope(format!("variants:{}", item.name)),
        );
    }
}

/// Adds the module names re-exported at a module's root.
fn add_module_exports(
    db: &RootDatabase,
    file: FileId,
    current: usize,
    resolved: &Resolved,
    push: &mut impl FnMut(Candidate),
) {
    let Some(facts) = db.package_facts(resolved.package) else {
        return;
    };
    let current_module = db
        .package_facts(current)
        .and_then(|facts| facts.file_module(file).cloned());
    for export in facts.exports(&resolved.path) {
        if !export_visible(
            export.visibility,
            resolved.package,
            &resolved.path,
            current,
            current_module.as_ref(),
        ) {
            continue;
        }
        if let Imported::Module(module) = export.target {
            push(module_candidate(
                db,
                current,
                module.package,
                &module.path,
                db.symbol_name(export.name).to_owned(),
            ));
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
    if resolved.package != current && !module_exposed(&facts, &resolved.path) {
        return;
    }
    let description = module_display(db, &resolved.path);
    let origin = origin_of(db, current, resolved.package);
    let bucket = if resolved.package == current {
        Bucket::Module
    } else {
        Bucket::Import
    };
    for export in facts.exports(&resolved.path) {
        if !export_visible(
            export.visibility,
            resolved.package,
            &resolved.path,
            current,
            current_module.as_ref(),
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
                let Some(kind) = crate::facts::declaration_kind(db, *key) else {
                    continue;
                };
                push(
                    Candidate::new(label, kind_of(kind), bucket, origin)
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
    let Some(current) = db.package_of(file) else {
        return;
    };
    let Some(facts) = db.package_facts(current) else {
        return;
    };
    let Some(module) = facts.file_module(file) else {
        return;
    };
    let description = module_display(db, module);
    let mut seen = std::collections::HashSet::new();
    if let Some(scope) = facts.scope(module) {
        for (namespace, name, declaration) in scope.declarations() {
            seen.insert(db.symbol_name(name).to_owned());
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
            seen.insert(import.name.clone());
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
    if let Some(globs) = scopes::file_glob_imports(db, file) {
        for import in globs {
            let FileImportTarget::Item { namespace, key } = import.target else {
                continue;
            };
            if !seen.insert(import.name.clone()) {
                continue;
            }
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
    if let Some(macro_prelude) = facts.macro_prelude() {
        if let Some(prelude_facts) = db.package_facts(macro_prelude.package) {
            for export in prelude_facts.exports(&macro_prelude.path) {
                if !export.visibility.is_public() {
                    continue;
                }
                let Imported::Item { namespace, key } = export.target else {
                    continue;
                };
                let name = db.symbol_name(export.name).to_owned();
                if !seen.insert(name.clone()) {
                    continue;
                }
                if namespace == Namespace::Macro {
                    if macro_matches(macro_kind_of_item(db, key), position) {
                        push(macro_candidate(
                            name,
                            position,
                            options,
                            Bucket::Prelude,
                            origin_of(db, current, macro_prelude.package),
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
                    name,
                    macro_facts,
                    position,
                    options,
                    Bucket::Prelude,
                    origin_of(db, current, macro_prelude.package),
                    Some("macro".to_owned()),
                    Some(DeclKey::from_item(key)),
                ));
            }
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
        let name = db.symbol_name(export.name).to_owned();
        if !seen.insert(name.clone()) {
            continue;
        }
        if namespace == Namespace::Macro {
            if macro_matches(macro_kind_of_item(db, key), position) {
                push(macro_candidate(
                    name,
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
            name,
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
    let package = db.package_of(key.file)?;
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
    let package = db.package_of(key.file)?;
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
pub(crate) fn module_candidate(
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
