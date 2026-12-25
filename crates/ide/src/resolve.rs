//! Header name resolution shared by navigation and syntax highlighting.
//!
//! The header phase binds a declaration's own name, the name an import
//! introduces, and a module declaration. Bodies and expressions are not part of
//! this graph; resolving a use inside a body belongs to inference (G3).
//!
//! The header facts carry no span, so every range here is read from the
//! revision's parse. A declaration is identified by its stable [`ItemKey`];
//! when a target lives in another file, the item is found by counting
//! declarations of the same kind and name in source order, which is the order
//! the header phase creates them in. The text is read for documentation
//! comments only.
//!
//! Two features share this module so they cannot disagree: navigation answers
//! the name under the cursor, and semantic tokens classify every name the
//! header phase can bind. [`resolve_reference`] is the lookup the token
//! classifier uses; it answers the kind and package of a name without reading
//! any text.

use seal_ast::{
    Ast, Item, ItemId, ItemKind, Param, PatternKind, TypeId, TypeKind, UsePath, UseSegment,
};
use seal_ide_db::{
    DeclKey, DeclKind, DefKind, Imported, ItemKey, ModuleScope, Namespace, RootDatabase, Visibility,
};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_vfs::{FileId, TextRange};

use crate::SymbolKind;
use crate::navigation::NavigationTarget;

/// What a name denotes in the header phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reference {
    /// A declaration of the package or of a dependency.
    Item {
        /// What the declaration introduces.
        kind: DefKind,
        /// The package that owns the declaration.
        package: usize,
    },
    /// A module.
    Module {
        /// The package that declares the module.
        package: usize,
    },
    /// An enum variant.
    Variant {
        /// The package that declares the enum.
        package: usize,
    },
}

impl Reference {
    /// Returns the package the resolved name lives in.
    pub(crate) fn package(&self) -> usize {
        match self {
            Self::Item { package, .. } | Self::Module { package } | Self::Variant { package } => {
                *package
            }
        }
    }
}

/// What the resolved name denotes.
pub(crate) enum ResolvedDetail {
    /// A declaration of the package or of a dependency.
    Item {
        /// What the declaration introduces.
        def: DefKind,
    },
    /// A module.
    Module,
    /// A variant of an enum.
    Variant,
    /// A local binding or parameter.
    Local,
}

/// One resolved name, with the metadata a hover shows.
pub(crate) struct Resolved {
    /// The declaration the name resolves to.
    pub(crate) target: NavigationTarget,
    /// What the resolved name denotes.
    pub(crate) detail: ResolvedDetail,
    /// The range of the name in the file the request came from.
    pub(crate) selection: TextRange,
}

/// The enclosing `impl` or `trait` that gives `Self` its meaning.
#[derive(Clone, Copy)]
enum SelfOwner {
    /// A trait declaration, identified by its name span.
    Trait(Span),
    /// An impl block, identified by its self type.
    Impl(TypeId),
}

/// Returns the innermost `impl` or `trait` containing `offset`.
fn enclosing_self_owner(ast: &Ast, offset: u32) -> Option<SelfOwner> {
    let mut best: Option<(u32, SelfOwner)> = None;
    for (_, item) in ast.item_arena().iter_enumerated() {
        let owner = match &item.kind {
            ItemKind::Trait(declaration) => SelfOwner::Trait(declaration.name_span),
            ItemKind::Impl(declaration) => SelfOwner::Impl(declaration.self_ty),
            _ => continue,
        };
        // The caret can sit at the closing boundary of an unclosed item, so
        // the whole item span answers inclusively.
        if item.span.lo().to_u32() > offset || offset > item.span.hi().to_u32() {
            continue;
        }
        let len = item.span.len();
        if best.is_none_or(|(best, _)| len < best) {
            best = Some((len, owner));
        }
    }
    best.map(|(_, owner)| owner)
}

/// Returns the declaration `Self` denotes at `offset`.
///
/// Inside an impl this is the concrete self type after alias expansion; a
/// primitive self type has no declaration and answers `None`. Inside a trait
/// declaration this is the trait itself.
pub(crate) fn self_type_key_at(
    db: &RootDatabase,
    file: FileId,
    ast: &Ast,
    text: &str,
    offset: u32,
) -> Option<DeclKey> {
    match enclosing_self_owner(ast, offset)? {
        SelfOwner::Trait(span) => {
            let name = text.get(span.lo().to_usize()..span.hi().to_usize())?;
            crate::completion::members::resolve_named_item(db, file, name, Namespace::Trait)
        }
        SelfOwner::Impl(ty) => {
            let ty = ast.ty(ty);
            let source = text.get(ty.span.lo().to_usize()..ty.span.hi().to_usize())?;
            crate::completion::members::resolve_type_key_at(db, file, source, Some(offset))
        }
    }
}

/// Returns the written self type text of the innermost `impl` or `trait`.
pub(crate) fn self_type_text_at(ast: &Ast, text: &str, offset: u32) -> Option<String> {
    let span = match enclosing_self_owner(ast, offset)? {
        SelfOwner::Trait(span) => span,
        SelfOwner::Impl(ty) => ast.ty(ty).span,
    };
    text.get(span.lo().to_usize()..span.hi().to_usize())
        .map(|name| name.trim().to_owned())
}

/// Returns whether `ty` is the synthetic `Self` path of a receiver shorthand.
///
/// The parser gives that path the parameter name span, so the equality is the
/// representation invariant fixed in D1; spans of written `self: Self` never
/// coincide because the two tokens occupy different ranges.
fn contains_synthetic_self(ast: &Ast, ty: TypeId, name_span: Span) -> bool {
    match &ast.ty(ty).kind {
        TypeKind::Path(path) => path.name_span == name_span,
        TypeKind::Pointer { pointee, .. } | TypeKind::RawPointer { pointee, .. } => {
            contains_synthetic_self(ast, *pointee, name_span)
        }
        _ => false,
    }
}

/// Returns the name span of a parameter's plain binding, if it has one.
fn param_binding_span(ast: &Ast, parameter: &Param) -> Option<Span> {
    ast.simple_binding(parameter.pattern)
        .map(|binding| binding.name_span)
}

/// Returns whether `parameter` was written with the receiver shorthand.
pub(crate) fn is_synthetic_self_param(ast: &Ast, parameter: &Param) -> bool {
    let Some(name_span) = param_binding_span(ast, parameter) else {
        return false;
    };
    contains_synthetic_self(ast, parameter.ty, name_span)
}

/// Returns the name spans that hold a synthetic `Self` receiver type.
fn synthetic_self_spans(ast: &Ast) -> Vec<Span> {
    ast.param_arena()
        .iter()
        .filter(|parameter| is_synthetic_self_param(ast, parameter))
        .filter_map(|parameter| param_binding_span(ast, parameter))
        .collect()
}

/// Resolves a real `Self` token under the cursor to its type or trait.
pub(crate) fn self_reference(
    db: &RootDatabase,
    file: FileId,
    ast: &Ast,
    offset: u32,
) -> Option<Resolved> {
    let (name, selection) = reference_name_at(ast, offset)?;
    resolve_self_name(db, file, ast, name, selection)
}

/// Resolves a reference name when it spells `Self`.
fn resolve_self_name(
    db: &RootDatabase,
    file: FileId,
    ast: &Ast,
    name: Symbol,
    selection: TextRange,
) -> Option<Resolved> {
    if db.symbol_name(name) != "Self" {
        return None;
    }
    let text = db.text(file)?;
    let text = text.as_ref();
    let key = self_type_key_at(db, file, ast, text, selection.start)?;
    decl_key_resolved(db, key, selection)
}

/// Resolves the name at `offset`, or `None` when the name is not bound here.
pub(crate) fn resolve(db: &RootDatabase, file: FileId, offset: u32) -> Option<Resolved> {
    let package = db.package_of(file)?;
    let parse = db.parse(file)?;
    let offset = offset.min(parse.text_len);

    if let Some((name, selection)) = import_name_at(&parse.ast, offset) {
        let facts = db.package_facts(package)?;
        let binding = facts.imports(file)?.get(name)?;
        return resolve_import(db, &binding.target, selection);
    }
    if let Some(resolved) = declaration_at(db, &parse.ast, parse.text_len, file, offset) {
        return Some(resolved);
    }
    if let Some(resolved) = reference_at(db, package, file, &parse.ast, offset) {
        return Some(resolved);
    }
    if let Some(resolved) = semantic_definition(db, file, offset) {
        return Some(resolved);
    }
    module_at(db, package, file, &parse.ast, offset)
}

/// Resolves a name in a body through the semantic snapshot.
///
/// The header phase stops at declarations and modules. A local binding, a call
/// inside a macro body, and a supermacro invocation are checked by inference,
/// so their stable facts are the only correct source. The lookup runs only
/// after every header answer, which keeps ordinary declarations authoritative.
fn semantic_definition(db: &RootDatabase, file: FileId, offset: u32) -> Option<Resolved> {
    let snapshot = db.semantic_snapshot(file)?;
    if let Some((local, selection)) = snapshot.file.local_at(offset) {
        return Some(Resolved {
            target: NavigationTarget {
                file,
                name: local.name.clone(),
                range: local.range,
                selection_range: local.range,
                kind: symbol_kind(local.kind),
            },
            detail: ResolvedDetail::Local,
            selection,
        });
    }
    let (key, selection) = if let Some(call) = snapshot.file.call_at(offset) {
        (call.target, call.range)
    } else if let Some(call) = snapshot.file.supermacro_call_at(offset) {
        (call.target, call.range)
    } else if let Some(method) = snapshot.file.method_at(offset) {
        (method.target?, method.range)
    } else if let Some(field) = snapshot.file.field_at(offset) {
        (field.target, field.range)
    } else {
        let variant = snapshot.file.variant_at(offset)?;
        (variant.target, variant.range)
    };
    decl_key_resolved(db, key, selection)
}

/// Resolves the declaration `key` names, top-level item or member.
///
/// A module-level declaration is located by its stable [`ItemKey`]. A member (a
/// field, a variant, or an implementation method) has no item key, so it is
/// located in its file by the declaration index that hover and completion use.
fn decl_key_resolved(db: &RootDatabase, key: DeclKey, selection: TextRange) -> Option<Resolved> {
    match key.kind {
        DeclKind::Item(kind) => {
            let item = ItemKey {
                file: key.file,
                kind,
                name: key.name,
                ordinal: key.ordinal,
            };
            item_key_resolved(db, item, selection)
        }
        DeclKind::Member(_) => {
            let (file, range, selection_range, kind) =
                crate::hover::declaration::declaration_target(db, key)?;
            Some(Resolved {
                target: NavigationTarget {
                    file,
                    name: db.symbol_name(key.name).to_owned(),
                    range,
                    selection_range,
                    kind: kind.into(),
                },
                detail: ResolvedDetail::Item { def: kind },
                selection,
            })
        }
    }
}

/// Returns the editor kind of a local binding.
fn symbol_kind(kind: seal_ide_db::LocalKind) -> SymbolKind {
    match kind {
        seal_ide_db::LocalKind::Const
        | seal_ide_db::LocalKind::ConstParameter
        | seal_ide_db::LocalKind::Static => SymbolKind::Constant,
        seal_ide_db::LocalKind::Parameter
        | seal_ide_db::LocalKind::Binding
        | seal_ide_db::LocalKind::Capture => SymbolKind::Other,
    }
}

/// Looks up `name` in `namespaces` as the header phase binds it.
///
/// Imports win over declarations, exactly as the compiler resolves a name in a
/// file, and a declaration wins over the implicit prelude. The answer names the
/// package so a caller can tell a standard-library binding from a local one.
pub(crate) fn resolve_reference(
    db: &RootDatabase,
    file: FileId,
    name: Symbol,
    namespaces: &[Namespace],
) -> Option<Reference> {
    let project = db.project()?;
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    if let Some(binding) = facts.imports(file).and_then(|imports| imports.get(name)) {
        return Some(match &binding.target {
            Imported::Module(module) => Reference::Module {
                package: module.package,
            },
            Imported::Item { key, .. } => Reference::Item {
                kind: key.kind,
                package: db.package_of(key.file).unwrap_or(package),
            },
            Imported::Variant { enum_key, .. } => Reference::Variant {
                package: db.package_of(enum_key.file).unwrap_or(package),
            },
        });
    }
    let module = facts.file_module(file)?;
    if let Some(reference) = lookup_scope(facts.scope(module), name, namespaces, package) {
        return Some(reference);
    }
    let prelude = project.packages.get(package)?.prelude.as_ref()?;
    if prelude.package == package {
        return None;
    }
    let prelude_facts = db.package_facts(prelude.package)?;
    for facts_module in prelude_facts.modules() {
        if !path_matches(db, facts_module.path.segments(), &prelude.module) {
            continue;
        }
        for export in prelude_facts.exports(&facts_module.path) {
            if export.name != name || export.visibility != Visibility::Public {
                continue;
            }
            let reference = match &export.target {
                Imported::Module(module) => Some(Reference::Module {
                    package: module.package,
                }),
                Imported::Item { key, namespace } => {
                    namespaces.contains(namespace).then_some(Reference::Item {
                        kind: key.kind,
                        package: db.package_of(key.file).unwrap_or(prelude.package),
                    })
                }
                Imported::Variant { enum_key, .. } => namespaces
                    .contains(&Namespace::Value)
                    .then_some(Reference::Variant {
                        package: db.package_of(enum_key.file).unwrap_or(prelude.package),
                    }),
            };
            if reference.is_some() {
                return reference;
            }
        }
    }
    None
}

/// Looks up `name` in one scope, trying every requested namespace.
fn lookup_scope(
    scope: Option<&ModuleScope>,
    name: Symbol,
    namespaces: &[Namespace],
    package: usize,
) -> Option<Reference> {
    let scope = scope?;
    for namespace in namespaces {
        if let Some(declaration) = scope.get(*namespace, name) {
            return Some(Reference::Item {
                kind: declaration.kind,
                package,
            });
        }
    }
    None
}

/// Returns whether a module path equals a list of segment names.
fn path_matches(db: &RootDatabase, segments: &[Symbol], expected: &[String]) -> bool {
    segments.len() == expected.len()
        && segments
            .iter()
            .zip(expected)
            .all(|(segment, name)| db.symbol_name(*segment) == name)
}

/// Resolves a name used in `offset`, as opposed to one declared there.
///
/// Header navigation answers the declaration under the cursor and the names an
/// import introduces; a type annotation, a call, or a field initializer is a
/// use. Highlighting classifies those uses, so navigation must agree with it:
/// this looks the spelling up as an import binding, a declaration of the file's
/// module, or a prelude declaration, in that order.
fn reference_at(
    db: &RootDatabase,
    package: usize,
    file: FileId,
    ast: &Ast,
    offset: u32,
) -> Option<Resolved> {
    let (name, selection) = reference_name_at(ast, offset)?;
    if let Some(resolved) = resolve_self_name(db, file, ast, name, selection) {
        return Some(resolved);
    }
    let facts = db.package_facts(package)?;
    if let Some(binding) = facts.imports(file).and_then(|imports| imports.get(name)) {
        return resolve_import(db, &binding.target, selection);
    }
    if let Some(module) = facts.file_module(file) {
        if let Some(resolved) = scope_reference(db, facts.scope(module), name, selection) {
            return Some(resolved);
        }
    }
    let project = db.project()?;
    let prelude = project.packages.get(package)?.prelude.as_ref()?;
    if prelude.package == package {
        return None;
    }
    let prelude_facts = db.package_facts(prelude.package)?;
    for (path, scope) in prelude_facts.scopes() {
        if !path_matches(db, path.segments(), &prelude.module) {
            continue;
        }
        if let Some(resolved) = scope_reference(db, Some(scope), name, selection) {
            return Some(resolved);
        }
    }
    None
}

/// Resolves `name` in one module scope, trying every namespace.
fn scope_reference(
    db: &RootDatabase,
    scope: Option<&ModuleScope>,
    name: Symbol,
    selection: TextRange,
) -> Option<Resolved> {
    let scope = scope?;
    for namespace in [
        Namespace::Value,
        Namespace::Type,
        Namespace::Trait,
        Namespace::Macro,
    ] {
        let Some(declaration) = scope.get(namespace, name) else {
            continue;
        };
        return item_key_resolved(db, declaration.key, selection);
    }
    None
}

/// Resolves the item a stable key names.
pub(crate) fn item_key_resolved(
    db: &RootDatabase,
    key: ItemKey,
    selection: TextRange,
) -> Option<Resolved> {
    let parse = db.parse(key.file)?;
    let item = item_at_key(&parse.ast, &key)?;
    Some(item_resolved(db, key.file, item, selection, parse.text_len))
}

/// Returns the name token at `offset` in any position that uses a name.
fn reference_name_at(ast: &Ast, offset: u32) -> Option<(Symbol, TextRange)> {
    let hit = |span: Span| {
        let range = span_range(span);
        range.contains(offset).then_some(range)
    };
    let synthetic = synthetic_self_spans(ast);
    for ty in ast.type_arena().iter() {
        let found = match &ty.kind {
            TypeKind::Path(path) if synthetic.contains(&path.name_span) => None,
            TypeKind::Path(path) => hit(path.name_span).map(|range| (path.name, range)),
            TypeKind::PathMulti {
                root,
                root_span,
                segments,
                ..
            } => hit(*root_span).map(|range| (*root, range)).or_else(|| {
                segments
                    .iter()
                    .find_map(|segment| hit(segment.name_span).map(|r| (segment.name, r)))
            }),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    for expression in ast.expr_arena().iter() {
        let found = match &expression.kind {
            seal_ast::ExprKind::Path {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            seal_ast::ExprKind::PathQualified {
                type_name,
                type_span,
                name,
                name_span,
                ..
            } => hit(*name_span)
                .map(|range| (*name, range))
                .or_else(|| hit(*type_span).map(|range| (*type_name, range))),
            seal_ast::ExprKind::PathMulti {
                root,
                root_span,
                segments,
                ..
            } => hit(*root_span).map(|range| (*root, range)).or_else(|| {
                segments
                    .iter()
                    .find_map(|segment| hit(segment.name_span).map(|r| (segment.name, r)))
            }),
            seal_ast::ExprKind::Field {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            seal_ast::ExprKind::MethodCall {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            seal_ast::ExprKind::Struct {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            seal_ast::ExprKind::Variant {
                type_name,
                type_span,
                name,
                name_span,
                ..
            } => hit(*name_span)
                .map(|range| (*name, range))
                .or_else(|| hit(*type_span).map(|range| (*type_name, range))),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    for pattern in ast.pattern_arena().iter() {
        let found = match &pattern.kind {
            PatternKind::Path {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            PatternKind::Variant {
                type_name,
                type_span,
                name,
                name_span,
                ..
            } => hit(*name_span)
                .map(|range| (*name, range))
                .or_else(|| hit(*type_span).map(|range| (*type_name, range))),
            PatternKind::Struct {
                name, name_span, ..
            } => hit(*name_span).map(|range| (*name, range)),
            PatternKind::Binding { .. }
            | PatternKind::Reference { .. }
            | PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Tuple(_)
            | PatternKind::Array { .. }
            | PatternKind::Or(_)
            | PatternKind::MacroCall(_)
            | PatternKind::Error => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Resolves the declaration whose name covers `offset` in the cursor's file.
fn declaration_at(
    db: &RootDatabase,
    ast: &Ast,
    text_len: u32,
    file: FileId,
    offset: u32,
) -> Option<Resolved> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        if let Some(resolved) = declaration_named(db, file, item, offset, text_len) {
            return Some(resolved);
        }
    }
    // A trait or an implementation item is declared inside its owner, so its
    // name is not one of the program's top-level items. The owner contributes
    // no name of its own, so the order between the two passes only decides
    // which declaration answers when a name is written twice in one span.
    let top_level: std::collections::HashSet<ItemId> =
        ast.program().items().iter().copied().collect();
    for (id, item) in ast.item_arena().iter_enumerated() {
        if top_level.contains(&id) {
            continue;
        }
        if let Some(resolved) = declaration_named(db, file, item, offset, text_len) {
            return Some(resolved);
        }
    }
    None
}

/// Returns the declaration of `item` when `offset` is on its name.
fn declaration_named(
    db: &RootDatabase,
    file: FileId,
    item: &Item,
    offset: u32,
    text_len: u32,
) -> Option<Resolved> {
    let (_, _, name_span) = item_identity(item)?;
    let selection = span_range(name_span).clamp(text_len);
    if !selection.contains(offset) {
        return None;
    }
    Some(item_resolved(db, file, item, selection, text_len))
}

/// Builds the target of a declaration.
fn item_resolved(
    db: &RootDatabase,
    file: FileId,
    item: &Item,
    selection: TextRange,
    text_len: u32,
) -> Resolved {
    let (def, name, name_span) = item_identity(item).expect("a resolved item has a name");
    Resolved {
        target: NavigationTarget {
            file,
            name: db.symbol_name(name).to_owned(),
            range: span_range(item.span).clamp(text_len),
            selection_range: span_range(name_span).clamp(text_len),
            kind: def.into(),
        },
        detail: ResolvedDetail::Item { def },
        selection,
    }
}

/// Returns the declared name and name span of an item, when it has one.
pub(crate) fn item_identity(item: &Item) -> Option<(DefKind, Symbol, Span)> {
    let (kind, name, name_span) = match &item.kind {
        ItemKind::Func(function) => (DefKind::Function, function.name, function.name_span),
        ItemKind::Const(constant) => (DefKind::Const, constant.name, constant.name_span),
        ItemKind::Static(stat) => (DefKind::Static, stat.name, stat.name_span),
        ItemKind::Struct(structure) => (DefKind::Struct, structure.name, structure.name_span),
        ItemKind::Union(union) => (DefKind::Union, union.name, union.name_span),
        ItemKind::OpaqueType(opaque) => (DefKind::OpaqueType, opaque.name, opaque.name_span),
        ItemKind::TypeAlias(alias) => (DefKind::TypeAlias, alias.name, alias.name_span),
        ItemKind::Enum(enumeration) => (DefKind::Enum, enumeration.name, enumeration.name_span),
        ItemKind::Trait(trait_decl) => (DefKind::Trait, trait_decl.name, trait_decl.name_span),
        ItemKind::TraitMethod(method) => (DefKind::TraitMethod, method.name, method.name_span),
        ItemKind::AssocTypeDecl(associated) => {
            (DefKind::AssocType, associated.name, associated.name_span)
        }
        ItemKind::AssocConst(associated) => {
            (DefKind::AssocConst, associated.name, associated.name_span)
        }
        ItemKind::ExternFunc(function) => {
            (DefKind::ExternFunction, function.name, function.name_span)
        }
        ItemKind::ExternStatic(stat) => (DefKind::ExternStatic, stat.name, stat.name_span),
        ItemKind::Macro(declaration) => (DefKind::Macro, declaration.name, declaration.name_span),
        ItemKind::Module(_)
        | ItemKind::Use(_)
        | ItemKind::Impl(_)
        | ItemKind::ExternBlock(_)
        | ItemKind::MacroCall(_)
        | ItemKind::Error => return None,
    };
    Some((kind, name, name_span))
}

/// Returns the item `key` names.
///
/// A key is assigned only to a declaration the module scope keeps, and a name
/// the source repeats keeps its first declaration: the compiler reports the
/// duplicate and never inserts the later one. Counting declarations of the same
/// kind and name in source order therefore lands on the exact item, and the
/// ordinal stays zero for every name a module actually contains.
pub(crate) fn item_at_key<'a>(ast: &'a Ast, key: &ItemKey) -> Option<&'a Item> {
    let mut ordinal = 0u32;
    for id in ast.program().items() {
        let item = ast.item(*id);
        let Some((def, name, _)) = item_identity(item) else {
            continue;
        };
        if def != key.kind || name != key.name {
            continue;
        }
        if ordinal == key.ordinal {
            return Some(item);
        }
        ordinal += 1;
    }
    None
}

/// Resolves an import binding to its declaration.
fn resolve_import(db: &RootDatabase, target: &Imported, selection: TextRange) -> Option<Resolved> {
    match target {
        Imported::Item { key, .. } => item_key_resolved(db, *key, selection),
        Imported::Module(module) => {
            module_resolved(db, module.package, module.path.segments(), selection)
        }
        Imported::Variant { enum_key, variant } => {
            let parse = db.parse(enum_key.file)?;
            let item = item_at_key(&parse.ast, enum_key)?;
            let ItemKind::Enum(enumeration) = &item.kind else {
                return None;
            };
            let declared = enumeration
                .variants
                .iter()
                .map(|id| parse.ast.variant(*id))
                .find(|declaration| declaration.name == *variant)?;
            Some(Resolved {
                target: NavigationTarget {
                    file: enum_key.file,
                    name: db.symbol_name(*variant).to_owned(),
                    range: span_range(declared.span).clamp(parse.text_len),
                    selection_range: span_range(declared.name_span).clamp(parse.text_len),
                    kind: SymbolKind::Enum,
                },
                detail: ResolvedDetail::Variant,
                selection,
            })
        }
    }
}

/// Resolves a module to the declaration of its path.
fn module_resolved(
    db: &RootDatabase,
    package: usize,
    segments: &[Symbol],
    selection: TextRange,
) -> Option<Resolved> {
    let facts = db.package_facts(package)?;
    let module = facts
        .modules()
        .iter()
        .find(|module| module.path.segments() == segments)?;
    let file = *module.files.first()?;
    let range = module_declaration(db, file, segments).unwrap_or_else(|| TextRange::empty(0));
    let name = if segments.is_empty() {
        db.project()?.packages.get(package)?.name.clone()
    } else {
        segments
            .iter()
            .map(|segment| db.symbol_name(*segment))
            .collect::<Vec<_>>()
            .join("::")
    };
    Some(Resolved {
        target: NavigationTarget {
            file,
            name,
            range,
            selection_range: range,
            kind: SymbolKind::Module,
        },
        detail: ResolvedDetail::Module,
        selection,
    })
}

/// Returns the range of the `module` declaration that names `segments`.
fn module_declaration(db: &RootDatabase, file: FileId, segments: &[Symbol]) -> Option<TextRange> {
    let parse = db.parse(file)?;
    for id in parse.ast.program().items() {
        let ItemKind::Module(declaration) = &parse.ast.item(*id).kind else {
            continue;
        };
        if declaration
            .path
            .iter()
            .copied()
            .eq(segments.iter().copied())
        {
            return Some(span_range(declaration.path_span));
        }
    }
    None
}

/// Returns the name an import introduces when `offset` is on it.
fn import_name_at(ast: &Ast, offset: u32) -> Option<(Symbol, TextRange)> {
    for id in ast.program().items() {
        let ItemKind::Use(declaration) = &ast.item(*id).kind else {
            continue;
        };
        if let Some(binding) = use_binding_at(&declaration.path, offset) {
            return Some(binding);
        }
    }
    None
}

/// Returns the binding an import path introduces at `offset`.
fn use_binding_at(path: &UsePath, offset: u32) -> Option<(Symbol, TextRange)> {
    if let Some(alias) = path.alias_span {
        let range = span_range(alias);
        if range.contains(offset) {
            return path.alias.map(|name| (name, range));
        }
    }
    if span_range(path.root_span).contains(offset) {
        return None;
    }
    let last = path.segments.len().checked_sub(1)?;
    for (index, segment) in path.segments.iter().enumerate() {
        match segment {
            UseSegment::Name { name, span, .. } => {
                let range = span_range(*span);
                if range.contains(offset) {
                    return (index == last).then(|| (path.alias.unwrap_or(*name), range));
                }
            }
            UseSegment::Group { items, .. } => {
                for item in items {
                    if let Some(alias) = item.alias_span {
                        let range = span_range(alias);
                        if range.contains(offset) {
                            return item.alias.map(|name| (name, range));
                        }
                    }
                    let range = span_range(item.name_span);
                    if range.contains(offset) {
                        return Some((item.alias.unwrap_or(item.name), range));
                    }
                }
            }
            UseSegment::Glob { .. } => {}
        }
    }
    None
}

/// Resolves a `module` declaration under the cursor.
fn module_at(
    db: &RootDatabase,
    package: usize,
    file: FileId,
    ast: &Ast,
    offset: u32,
) -> Option<Resolved> {
    for id in ast.program().items() {
        let ItemKind::Module(declaration) = &ast.item(*id).kind else {
            continue;
        };
        if span_range(declaration.path_span).contains(offset) {
            let facts = db.package_facts(package)?;
            let path = facts.file_module(file)?;
            return module_resolved(
                db,
                package,
                path.segments(),
                span_range(declaration.path_span),
            );
        }
    }
    None
}

/// Converts a compiler span into a file range.
pub(crate) fn span_range(span: Span) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}
