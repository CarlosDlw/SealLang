//! Import expansion and resolution.
//!
//! `use` paths are absolute: they start at the package root (`root`), at a
//! top-level module of the current package, or at a dependency alias. Every
//! import is expanded into one binding per imported name. The bindings live in
//! the file's [`ImportTable`], so two fragments of one module never share the
//! names they imported.

use seal_ast::{ItemKind, UsePath, UseRoot, UseSegment};
use seal_def::{ModuleId, PackageId, Visibility};
use seal_diagnostics::DiagCtxt;
use seal_error_codes as codes;
use seal_span::{FileId, Span};
use seal_symbol::{Interner, Symbol};

use crate::module::{
    ExportTarget, GlobCandidate, GlobEntry, ImportBinding, ImportTable, ImportTarget, ItemClass,
    ModuleGraph,
};

/// One fully expanded import or re-export.
#[derive(Clone)]
pub(super) struct Leaf {
    pub(super) root: UseRoot,
    pub(super) root_span: Span,
    pub(super) names: Vec<(Symbol, Span)>,
    pub(super) alias: Option<(Symbol, Span)>,
    pub(super) span: Span,
    /// The `*` span when this leaf is a glob.
    pub(super) glob: Option<Span>,
}

/// Resolves every `use` declaration of every file.
pub(crate) fn resolve_imports(
    graph: &ModuleGraph,
    asts: &[(FileId, &seal_ast::Ast)],
    dcx: &DiagCtxt,
    interner: &Interner,
) -> Vec<ImportTable> {
    let mut tables = vec![ImportTable::default(); asts.len()];
    for (index, (file, ast)) in asts.iter().enumerate() {
        let Some(&package) = graph.file_package.get(file) else {
            continue;
        };
        let Some(&module) = graph.file_module.get(file) else {
            continue;
        };
        let cfg = &graph.packages[package].cfg;
        if !crate::cfg::module_enabled(ast, cfg, interner) {
            continue;
        }
        for &item_id in ast.program().items() {
            let item = ast.item(item_id);
            let ItemKind::Use(declaration) = &item.kind else {
                continue;
            };
            // `public use` and `internal use` are re-exports; they expose a
            // module binding, but they do not import anything into this file.
            if declaration.visibility.is_some() {
                continue;
            }
            if ast
                .item_cfg(item_id)
                .is_some_and(|condition| !cfg.evaluate(ast, condition, interner))
            {
                continue;
            }
            resolve_declaration(
                graph,
                &mut tables[index],
                package,
                module,
                &declaration.path,
                dcx,
                interner,
            );
        }
    }
    tables
}

pub(super) fn resolve_declaration(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    package: PackageId,
    module: ModuleId,
    path: &UsePath,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    let leaves = expand(path);
    for leaf in leaves {
        if leaf.glob.is_some() {
            resolve_glob(graph, table, package, module, &leaf, dcx, interner);
            continue;
        }
        let local = local_name(&leaf, interner);
        let had_binding = table.get(local).is_some();
        resolve_leaf(graph, table, package, module, &leaf, dcx, interner);
        if !had_binding && table.get(local).is_none() {
            table.poison(local);
        }
    }
}

/// Returns the local name a leaf binds, mirroring [`bind_module`].
fn local_name(leaf: &Leaf, interner: &Interner) -> Symbol {
    leaf.alias
        .map(|(alias, _)| alias)
        .or_else(|| leaf.names.last().map(|(name, _)| *name))
        .or_else(|| leaf.root.name())
        .unwrap_or_else(|| interner.intern("root"))
}

/// Expands groups into one leaf per imported name.
pub(super) fn expand(path: &UsePath) -> Vec<Leaf> {
    let mut leaves = vec![Leaf {
        root: path.root,
        root_span: path.root_span,
        names: Vec::new(),
        alias: path
            .alias
            .zip(path.alias_span)
            .or_else(|| path.alias.map(|alias| (alias, path.span))),
        span: path.span,
        glob: None,
    }];

    for segment in &path.segments {
        match segment {
            UseSegment::Name { name, span, .. } => {
                for leaf in &mut leaves {
                    leaf.names.push((*name, *span));
                }
            }
            UseSegment::Glob { span, .. } => {
                for leaf in &mut leaves {
                    leaf.glob = Some(*span);
                }
            }
            UseSegment::Group { items, .. } => {
                let mut next = Vec::new();
                for leaf in &leaves {
                    for item in items {
                        let mut expanded = leaf.clone();
                        expanded.names.push((item.name, item.name_span));
                        if let Some(alias) = item.alias {
                            expanded.alias = Some((alias, item.alias_span.unwrap_or(item.span)));
                        }
                        next.push(expanded);
                    }
                }
                leaves = next;
            }
        }
    }
    leaves
}

fn resolve_glob(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    package: PackageId,
    module: ModuleId,
    leaf: &Leaf,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    let glob_span = leaf
        .glob
        .expect("a glob leaf records the span of its `*` segment");
    let mut current = match resolve_root(graph, package, leaf, dcx, interner) {
        Some(module) => module,
        None => return,
    };

    let mut enum_target = None;
    for (index, (name, span)) in leaf.names.iter().enumerate() {
        if let Some(lookup) = graph.module_lookup(current, *name) {
            if !module_target_reachable(
                graph,
                package,
                lookup.module,
                lookup.export,
                *span,
                dcx,
                interner,
            ) {
                return;
            }
            current = lookup.module;
            continue;
        }
        let Some(item) = graph.item_lookup(current, *name) else {
            unresolved(dcx, interner, *span, *name);
            return;
        };
        if index + 1 != leaf.names.len() {
            dcx.error(format!(
                "`{}` is not a module and cannot prefix another segment",
                interner.resolve(*name)
            ))
            .code(codes::E2073.diag_code())
            .primary(*span, "this segment is not a module")
            .help("name a module, or end the path at an enum glob")
            .emit();
            return;
        }
        enum_target = Some(item);
    }

    let mut candidates = Vec::new();
    if let Some(enum_item) = enum_target {
        if enum_item.info.class != ItemClass::Enum {
            glob_target_not_members(dcx, interner, enum_item.info.span, enum_item.name);
            return;
        }
        let accessible = visible(
            graph,
            package,
            module,
            enum_item.module,
            enum_item.info.visibility,
            enum_item.export,
            enum_item.info.span,
            dcx,
            interner,
        );
        if !accessible {
            return;
        }
        let glob = table.push_glob(GlobEntry {
            span: leaf.span,
            glob_span,
        });
        let variants = graph
            .variant_names(enum_item.module, enum_item.name)
            .expect("an enum item has a variant registry entry");
        for variant in variants {
            candidates.push((
                *variant,
                GlobCandidate {
                    target: ImportTarget::Variant {
                        module: enum_item.module,
                        enum_name: enum_item.name,
                        variant_name: *variant,
                    },
                    glob,
                    declaration_span: enum_item.info.span,
                },
            ));
        }
    } else {
        let glob = table.push_glob(GlobEntry {
            span: leaf.span,
            glob_span,
        });
        expand_module_glob(graph, package, module, current, glob, &mut candidates);
    }

    candidates.sort_by(|(left_name, left), (right_name, right)| {
        left_name
            .cmp(right_name)
            .then(left.declaration_span.cmp(&right.declaration_span))
    });
    for (name, candidate) in candidates {
        table.add_glob_candidate(name, candidate);
    }
}

fn expand_module_glob(
    graph: &ModuleGraph,
    package: PackageId,
    from: ModuleId,
    target: ModuleId,
    glob: usize,
    candidates: &mut Vec<(Symbol, GlobCandidate)>,
) {
    for (&(item_module, name, _namespace), info) in &graph.items {
        if item_module != target
            || !visibility_ok(graph, package, from, item_module, info.visibility, None)
        {
            continue;
        }
        candidates.push((
            name,
            GlobCandidate {
                target: ImportTarget::Item {
                    module: item_module,
                    name,
                    namespace: info.namespace,
                },
                glob,
                declaration_span: info.span,
            },
        ));
    }

    for (&(owner, name, _namespace), binding) in &graph.exports {
        if owner != target {
            continue;
        }
        let target = match binding.target {
            ExportTarget::Module { module } => {
                if !visibility_ok(
                    graph,
                    package,
                    from,
                    module,
                    binding.visibility,
                    Some(*binding),
                ) {
                    continue;
                }
                ImportTarget::Module { module }
            }
            ExportTarget::Item {
                module,
                name: target_name,
                namespace,
            } => {
                if !visibility_ok(
                    graph,
                    package,
                    from,
                    module,
                    binding.visibility,
                    Some(*binding),
                ) {
                    continue;
                }
                ImportTarget::Item {
                    module,
                    name: target_name,
                    namespace,
                }
            }
            ExportTarget::Variant {
                module,
                enum_name,
                variant_name,
            } => {
                if !visibility_ok(
                    graph,
                    package,
                    from,
                    module,
                    binding.visibility,
                    Some(*binding),
                ) {
                    continue;
                }
                ImportTarget::Variant {
                    module,
                    enum_name,
                    variant_name,
                }
            }
        };
        candidates.push((
            name,
            GlobCandidate {
                target,
                glob,
                declaration_span: binding.span,
            },
        ));
    }

    for (&(parent, name), child) in &graph.children {
        if parent != target {
            continue;
        }
        if graph.modules[*child].package != package && !graph.modules[*child].exposed {
            continue;
        }
        candidates.push((
            name,
            GlobCandidate {
                target: ImportTarget::Module { module: *child },
                glob,
                declaration_span: graph.modules[*child].declaration_span,
            },
        ));
    }
}

fn glob_target_not_members(dcx: &DiagCtxt, interner: &Interner, span: Span, name: Symbol) {
    dcx.error(format!(
        "`{}` does not expose any names to a glob",
        interner.resolve(name)
    ))
    .code(codes::E2104.diag_code())
    .primary(span, "this target is not a module or enum")
    .help("write `use path::module::*;` or `use path::Enum::*;`")
    .emit();
}

fn resolve_leaf(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    package: PackageId,
    module: ModuleId,
    leaf: &Leaf,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    let mut current = match resolve_root(graph, package, leaf, dcx, interner) {
        Some(module) => module,
        None => return,
    };

    let (last, prefix) = match leaf.names.split_last() {
        Some((last, prefix)) => (Some(*last), prefix),
        None => (None, &[][..]),
    };

    let mut enum_prefix = None;
    for (index, (name, span)) in prefix.iter().enumerate() {
        match graph.module_lookup(current, *name) {
            Some(lookup) => {
                if !export_reachable(graph, package, lookup.export, *span, dcx, interner) {
                    return;
                }
                current = lookup.module;
            }
            None => {
                let Some(item) = graph.item_lookup(current, *name) else {
                    unresolved(dcx, interner, *span, *name);
                    return;
                };
                if index + 1 != prefix.len() {
                    dcx.error(format!(
                        "`{}` is not a module and cannot prefix another segment",
                        interner.resolve(*name)
                    ))
                    .code(codes::E2073.diag_code())
                    .primary(*span, "this segment is not a module")
                    .help("name a module, or end the path at a variant of this enum")
                    .emit();
                    return;
                }
                if item.info.class != crate::module::ItemClass::Enum {
                    non_enum_variant_prefix(dcx, interner, item.info.class, *name, *span);
                    return;
                }
                enum_prefix = Some(item);
                break;
            }
        }
    }

    let Some((name, name_span)) = last else {
        // `use a;` imports the module itself.
        let local = leaf.alias.map_or_else(
            || leaf.root.name().unwrap_or_else(|| interner.intern("root")),
            |(alias, _)| alias,
        );
        bind_module(
            graph, table, package, module, current, None, local, leaf, dcx, interner,
        );
        return;
    };

    if let Some(enum_item) = enum_prefix {
        bind_variant(
            graph, table, package, module, enum_item, name, name_span, name, name_span, leaf, dcx,
            interner,
        );
        return;
    }

    let child = graph.module_lookup(current, name);
    let item = graph.item_lookup(current, name);
    if let Some(variant) = graph.variant_lookup(current, name) {
        if child.is_some() || item.is_some() {
            dcx.error(format!(
                "the name `{}` denotes more than one kind of name",
                interner.resolve(name)
            ))
            .code(codes::E2074.diag_code())
            .primary(name_span, "this name is ambiguous")
            .help("import the names with different aliases")
            .emit();
            return;
        }
        let enum_item = crate::module::ItemLookup {
            info: variant.info,
            export: variant.export,
            module: variant.module,
            name: variant.enum_name,
        };
        bind_variant(
            graph,
            table,
            package,
            module,
            enum_item,
            variant.name,
            name_span,
            name,
            name_span,
            leaf,
            dcx,
            interner,
        );
        return;
    }
    match (child, item) {
        (Some(_), Some(_)) => {
            dcx.error(format!(
                "the name `{}` denotes both a module and an item",
                interner.resolve(name)
            ))
            .code(codes::E2074.diag_code())
            .primary(name_span, "this name is ambiguous")
            .help("import the module and the item with different aliases")
            .emit();
        }
        (Some(child), None) => {
            let local = leaf.alias.map_or(name, |(alias, _)| alias);
            bind_module(
                graph,
                table,
                package,
                module,
                child.module,
                child.export,
                local,
                leaf,
                dcx,
                interner,
            );
        }
        (None, Some(item)) => {
            let accessible = visible(
                graph,
                package,
                module,
                item.module,
                item.info.visibility,
                item.export,
                item.info.span,
                dcx,
                interner,
            );
            if !accessible {
                return;
            }
            let local = leaf.alias.map_or(name, |(alias, _)| alias);
            let local_span = leaf.alias.map_or(name_span, |(_, span)| span);
            insert(
                graph,
                table,
                module,
                local,
                local_span,
                ImportTarget::Item {
                    module: item.module,
                    name: item.name,
                    namespace: item.info.namespace,
                },
                item.export
                    .map_or(item.info.visibility, |binding| binding.visibility),
                leaf.span,
                dcx,
                interner,
            );
        }
        (None, None) => unresolved(dcx, interner, name_span, name),
    }
}

fn resolve_root(
    graph: &ModuleGraph,
    package: PackageId,
    leaf: &Leaf,
    dcx: &DiagCtxt,
    interner: &Interner,
) -> Option<ModuleId> {
    let root = graph.packages[package].root;
    match leaf.root {
        UseRoot::Root => Some(root),
        UseRoot::Name(name) => {
            if let Some(lookup) = graph.module_lookup(root, name) {
                if !export_reachable(graph, package, lookup.export, leaf.root_span, dcx, interner) {
                    return None;
                }
                return Some(lookup.module);
            }
            if let Some(dependency) = graph.packages[package]
                .dependencies
                .iter()
                .find(|dependency| dependency.alias == name)
            {
                return Some(graph.packages[dependency.package].root);
            }
            dcx.error(format!(
                "cannot find the module or dependency `{}`",
                interner.resolve(name)
            ))
            .code(codes::E2073.diag_code())
            .primary(leaf.root_span, "this import does not resolve")
            .help("name a top-level module of this package, a dependency alias, or `root`")
            .emit();
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_variant(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    package: PackageId,
    module: ModuleId,
    enum_item: crate::module::ItemLookup,
    variant_name: Symbol,
    variant_span: Span,
    local_name: Symbol,
    local_span: Span,
    leaf: &Leaf,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    let accessible = visible(
        graph,
        package,
        module,
        enum_item.module,
        enum_item.info.visibility,
        enum_item.export,
        enum_item.info.span,
        dcx,
        interner,
    );
    if !accessible {
        return;
    }
    let Some(variants) = graph.variant_names(enum_item.module, enum_item.name) else {
        dcx.bug("an enum item has no variant registry entry");
    };
    if !variants.contains(&variant_name) {
        let enum_name = interner.resolve(enum_item.name);
        let declared: Vec<String> = variants
            .iter()
            .map(|variant| format!("`{}`", interner.resolve(*variant)))
            .collect();
        let help = if declared.is_empty() {
            "this enum declares no variants".to_owned()
        } else {
            format!("the enum declares {}", declared.join(", "))
        };
        dcx.error(format!(
            "the enum `{enum_name}` has no variant `{}`",
            interner.resolve(variant_name)
        ))
        .code(codes::E2032.diag_code())
        .primary(variant_span, "this variant is not declared")
        .help(help)
        .emit();
        return;
    }
    let local = leaf.alias.map_or(local_name, |(alias, _)| alias);
    let local_span = leaf.alias.map_or(local_span, |(_, span)| span);
    insert(
        graph,
        table,
        module,
        local,
        local_span,
        ImportTarget::Variant {
            module: enum_item.module,
            enum_name: enum_item.name,
            variant_name,
        },
        enum_item
            .export
            .map_or(enum_item.info.visibility, |binding| binding.visibility),
        leaf.span,
        dcx,
        interner,
    );
}

fn non_enum_variant_prefix(
    dcx: &DiagCtxt,
    interner: &Interner,
    class: crate::module::ItemClass,
    name: Symbol,
    span: Span,
) {
    match class {
        crate::module::ItemClass::TypeAlias => {
            dcx.error(format!(
                "the type alias `{}` cannot name an enum for a variant import",
                interner.resolve(name)
            ))
            .code(codes::E2097.diag_code())
            .primary(span, "this prefix is a type alias")
            .help("use the underlying enum name")
            .emit();
        }
        crate::module::ItemClass::Enum => {
            dcx.bug("an enum prefix is not reported as a non-enum prefix");
        }
        crate::module::ItemClass::NominalType
        | crate::module::ItemClass::Trait
        | crate::module::ItemClass::Macro
        | crate::module::ItemClass::Value => {
            dcx.error(format!(
                "`{}` is not an enum, so it has no variants",
                interner.resolve(name)
            ))
            .code(codes::E2108.diag_code())
            .primary(span, "this prefix is not an enum")
            .help("name the enum that declares the variant")
            .emit();
        }
    }
}

fn module_target_reachable(
    graph: &ModuleGraph,
    package: PackageId,
    target: ModuleId,
    export: Option<crate::module::ExportBinding>,
    span: Span,
    dcx: &DiagCtxt,
    interner: &Interner,
) -> bool {
    if !export_reachable(graph, package, export, span, dcx, interner) {
        return false;
    }
    let target_package = graph.modules[target].package;
    if target_package != package && !graph.modules[target].exposed {
        dcx.error(format!(
            "the module `{}` is not part of the public API",
            graph.modules[target].path.display(interner)
        ))
        .code(codes::E2080.diag_code())
        .primary(span, "this import reaches a private module")
        .help("expose the module in `[package.api]`, or keep the import inside its package")
        .emit();
        return false;
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn bind_module(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    package: PackageId,
    module: ModuleId,
    target: ModuleId,
    export: Option<crate::module::ExportBinding>,
    local: Symbol,
    leaf: &Leaf,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    if !module_target_reachable(graph, package, target, export, leaf.span, dcx, interner) {
        return;
    }
    let target_package = graph.modules[target].package;
    let visibility = if target_package == package {
        Visibility::Internal
    } else {
        Visibility::Public
    };
    insert(
        graph,
        table,
        module,
        local,
        leaf.root_span,
        ImportTarget::Module { module: target },
        visibility,
        leaf.span,
        dcx,
        interner,
    );
}

/// Why a name cannot be reached from an importing module.
#[derive(Clone, Copy)]
enum VisibilityFailure {
    ExportInternal,
    ExportNotExposed,
    NotPublic,
    ModuleNotExposed,
    Private,
}

/// Returns why `target_module`'s name is invisible, without reporting.
fn visibility_failure(
    graph: &ModuleGraph,
    package: PackageId,
    from: ModuleId,
    target_module: ModuleId,
    visibility: Visibility,
    export: Option<crate::module::ExportBinding>,
) -> Option<VisibilityFailure> {
    if let Some(export) = export {
        let owner = export.module;
        let owner_package = graph.modules[owner].package;
        if export.visibility == Visibility::Internal && owner_package != package {
            return Some(VisibilityFailure::ExportInternal);
        }
        if owner_package != package && !graph.modules[owner].exposed {
            return Some(VisibilityFailure::ExportNotExposed);
        }
    }
    let target_package = graph.modules[target_module].package;
    if target_package != package {
        if visibility != Visibility::Public {
            return Some(VisibilityFailure::NotPublic);
        }
        if !graph.modules[target_module].exposed {
            return Some(VisibilityFailure::ModuleNotExposed);
        }
        return None;
    }
    if visibility != Visibility::Private {
        return None;
    }
    if graph.modules[from]
        .path
        .starts_with(&graph.modules[target_module].path)
    {
        return None;
    }
    Some(VisibilityFailure::Private)
}

/// Returns whether a name is visible from `from`, without reporting.
fn visibility_ok(
    graph: &ModuleGraph,
    package: PackageId,
    from: ModuleId,
    target_module: ModuleId,
    visibility: Visibility,
    export: Option<crate::module::ExportBinding>,
) -> bool {
    visibility_failure(graph, package, from, target_module, visibility, export).is_none()
}

#[allow(clippy::too_many_arguments)]
fn visible(
    graph: &ModuleGraph,
    package: PackageId,
    from: ModuleId,
    target_module: ModuleId,
    visibility: Visibility,
    export: Option<crate::module::ExportBinding>,
    item_span: Span,
    dcx: &DiagCtxt,
    interner: &Interner,
) -> bool {
    let Some(failure) = visibility_failure(graph, package, from, target_module, visibility, export)
    else {
        return true;
    };
    match failure {
        VisibilityFailure::ExportInternal => {
            dcx.error("the re-export is internal to its package")
                .code(codes::E2072.diag_code())
                .primary(
                    item_span,
                    "this re-export is not visible outside its package",
                )
                .help("use a public re-export, or keep the import inside the package")
                .emit();
        }
        VisibilityFailure::ExportNotExposed => {
            let owner = export
                .expect("an export failure carries its export binding")
                .module;
            dcx.error(format!(
                "the re-export module `{}` is not exposed",
                graph.modules[owner].path.display(interner)
            ))
            .code(codes::E2080.diag_code())
            .primary(item_span, "this re-export is not reachable")
            .help("expose the module in `[package.api]`")
            .emit();
        }
        VisibilityFailure::NotPublic => {
            dcx.error(format!(
                "the item is `{}` and is not visible outside its package",
                visibility.as_str()
            ))
            .code(codes::E2072.diag_code())
            .primary(item_span, "declared here")
            .help("make the item `public`, or keep the import inside its package")
            .emit();
        }
        VisibilityFailure::ModuleNotExposed => {
            dcx.error(format!(
                "the item is public, but the module `{}` is not exposed",
                graph.modules[target_module].path.display(interner)
            ))
            .code(codes::E2080.diag_code())
            .primary(item_span, "declared here")
            .help("expose the module in `[package.api]`")
            .emit();
        }
        VisibilityFailure::Private => {
            dcx.error("the item is private and is not visible from this module")
                .code(codes::E2072.diag_code())
                .primary(item_span, "declared here")
                .help(
                    "make the item `internal`, or import it from a module inside the declaring one",
                )
                .emit();
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn insert(
    graph: &ModuleGraph,
    table: &mut ImportTable,
    module: ModuleId,
    local: Symbol,
    name_span: Span,
    target: ImportTarget,
    visibility: Visibility,
    span: Span,
    dcx: &DiagCtxt,
    interner: &Interner,
) {
    if table.get(local).is_some() {
        dcx.error(format!(
            "the import name `{}` is already used by another import",
            interner.resolve(local)
        ))
        .code(codes::E2078.diag_code())
        .primary(name_span, "duplicate import name")
        .help("rename one of the imports with `as`")
        .emit();
        return;
    }
    // The conflict is per namespace: importing a trait does not collide with a
    // macro of the same name, because the two never answer the same lookup.
    let namespace = match target {
        ImportTarget::Item { namespace, .. } => Some(namespace),
        ImportTarget::Variant { .. } => Some(crate::module::Namespace::Value),
        ImportTarget::Module { .. } => None,
    };
    if let Some(namespace) = namespace
        && graph.items.contains_key(&(module, local, namespace))
    {
        dcx.error(format!(
            "the import name `{}` conflicts with an item of this module",
            interner.resolve(local)
        ))
        .code(codes::E2077.diag_code())
        .primary(name_span, "this import name is already declared")
        .help("import the name with an alias")
        .emit();
        return;
    }
    if graph.children.contains_key(&(module, local)) {
        dcx.error(format!(
            "the import name `{}` conflicts with a submodule",
            interner.resolve(local)
        ))
        .code(codes::E2077.diag_code())
        .primary(name_span, "this import name is already declared")
        .help("import the name with an alias")
        .emit();
        return;
    }
    table.insert(
        local,
        ImportBinding {
            target,
            span,
            name_span,
            visibility,
        },
    );
}

/// Checks that a re-export used by an import is reachable from the importing
/// package. A `public` export needs its declaring module in the API; an
/// `internal` export is usable only inside its package.
fn export_reachable(
    graph: &ModuleGraph,
    package: PackageId,
    export: Option<crate::module::ExportBinding>,
    span: Span,
    dcx: &DiagCtxt,
    interner: &Interner,
) -> bool {
    let Some(export) = export else {
        return true;
    };
    let owner = export.module;
    let owner_package = graph.modules[owner].package;
    if export.visibility == Visibility::Internal && owner_package != package {
        dcx.error("the re-export is internal to its package")
            .code(codes::E2072.diag_code())
            .primary(span, "this re-export is not visible outside its package")
            .help("use a public re-export, or keep the import inside the package")
            .emit();
        return false;
    }
    if owner_package != package && !graph.modules[owner].exposed {
        dcx.error(format!(
            "the re-export module `{}` is not exposed",
            graph.modules[owner].path.display(interner)
        ))
        .code(codes::E2080.diag_code())
        .primary(span, "this re-export is not reachable")
        .help("expose the module in `[package.api]`")
        .emit();
        return false;
    }
    true
}

fn unresolved(dcx: &DiagCtxt, interner: &Interner, span: Span, name: Symbol) {
    dcx.error(format!(
        "cannot find `{}` in the imported module",
        interner.resolve(name)
    ))
    .code(codes::E2073.diag_code())
    .primary(span, "this name does not resolve")
    .help("check the spelling, or declare the item in the module")
    .emit();
}
