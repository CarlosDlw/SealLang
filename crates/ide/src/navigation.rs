//! Header-level navigation: definition, declaration, type definition, hover.
//!
//! A request resolves one name at one offset. The header phase binds three
//! kinds of name: a declaration's own name, the name an import introduces, and
//! a module declaration. Bodies and expressions are not part of this graph;
//! resolving a use inside a body belongs to inference (G3), so this module
//! answers nothing there instead of guessing.
//!
//! The header facts carry no span, so every range here is read from the
//! revision's parse. A declaration is identified by its stable [`ItemKey`]; when
//! a target lives in another file, the item is found by counting declarations
//! of the same kind and name in source order, which is the order the header
//! phase creates them in. The text is read for documentation comments only.

use seal_ast::{Ast, Item, ItemKind, UsePath, UseSegment};
use seal_ide_db::{DefKind, Imported, ItemKey, RootDatabase, Visibility};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_vfs::{FileId, TextRange};

use crate::SymbolKind;

/// Where a name is declared, in editor terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationTarget {
    /// The file that declares the name.
    pub file: FileId,
    /// The declared name, as written in its package.
    pub name: String,
    /// The range of the whole declaration.
    pub range: TextRange,
    /// The range of the declared name.
    pub selection_range: TextRange,
    /// What the declaration introduces.
    pub kind: SymbolKind,
}

/// The information a hover request shows for a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// The markdown shown to the user.
    pub contents: String,
    /// The range of the name the hover describes.
    pub range: TextRange,
}

/// Resolves the name at `offset` to its declaration.
pub(crate) fn definition(db: &RootDatabase, file: FileId, offset: u32) -> Option<NavigationTarget> {
    resolve(db, file, offset).map(|resolved| resolved.target)
}

/// Resolves the name at `offset` to the item that declares it.
///
/// A declaration and a definition coincide in the header phase: the trait and
/// implementation distinctions that would separate them are not resolved yet,
/// so the two features answer the same target and the protocol advertises both.
pub(crate) fn declaration(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
) -> Option<NavigationTarget> {
    resolve(db, file, offset).map(|resolved| resolved.target)
}

/// Resolves the name at `offset` to the declaration of its type.
///
/// Only names that denote a type answer: a struct, union, enum, or type alias.
/// A value or function name needs inference to name its type, which the header
/// phase does not have.
pub(crate) fn type_definition(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
) -> Option<NavigationTarget> {
    let resolved = resolve(db, file, offset)?;
    let ResolvedDetail::Item { def, .. } = resolved.detail else {
        return None;
    };
    matches!(
        def,
        DefKind::Struct | DefKind::Union | DefKind::Enum | DefKind::TypeAlias | DefKind::OpaqueType
    )
    .then_some(resolved.target)
}

/// Renders the hover of the name at `offset`.
pub(crate) fn hover(db: &RootDatabase, file: FileId, offset: u32) -> Option<Hover> {
    let resolved = resolve(db, file, offset)?;
    let mut contents = match &resolved.detail {
        ResolvedDetail::Item { def, visibility } => format!(
            "{} {} {}",
            visibility.as_str(),
            def.description(),
            resolved.target.name
        ),
        ResolvedDetail::Module => format!("module {}", resolved.target.name),
        ResolvedDetail::Variant { of } => {
            format!("enum variant {}::{}", of, resolved.target.name)
        }
    };
    if let Some(docs) = &resolved.docs {
        contents.push_str("\n\n");
        contents.push_str(docs);
    }
    Some(Hover {
        contents,
        range: resolved.selection,
    })
}

/// What the resolved name denotes.
enum ResolvedDetail {
    /// A declaration of the package or of a dependency.
    Item {
        /// What the declaration introduces.
        def: DefKind,
        /// The declared visibility.
        visibility: Visibility,
    },
    /// A module.
    Module,
    /// A variant of the enum named by the payload.
    Variant {
        /// The enum's name.
        of: String,
    },
}

/// One resolved name, with the metadata a hover shows.
struct Resolved {
    target: NavigationTarget,
    detail: ResolvedDetail,
    docs: Option<String>,
    /// The range of the name in the file the request came from.
    selection: TextRange,
}

/// Resolves the name at `offset`, or `None` when the name is not bound here.
fn resolve(db: &RootDatabase, file: FileId, offset: u32) -> Option<Resolved> {
    let project = db.project()?;
    let package = project.package_of_file(file)?;
    let parse = db.parse(file)?;
    let text = db.text(file)?;
    let offset = offset.min(parse.text_len);

    if let Some((name, selection)) = import_name_at(&parse.ast, offset) {
        let facts = db.package_facts(package)?;
        let binding = facts.imports(file)?.get(name)?;
        return resolve_import(db, &binding.target, selection);
    }
    if let Some(resolved) = declaration_at(db, &parse.ast, text, parse.text_len, file, offset) {
        return Some(resolved);
    }
    module_at(db, package, file, &parse.ast, offset)
}

/// Resolves the declaration whose name covers `offset` in the cursor's file.
fn declaration_at(
    db: &RootDatabase,
    ast: &Ast,
    text: &str,
    text_len: u32,
    file: FileId,
    offset: u32,
) -> Option<Resolved> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        let Some((_, _, name_span)) = item_identity(item) else {
            continue;
        };
        let selection = span_range(name_span).clamp(text_len);
        if !selection.contains(offset) {
            continue;
        }
        return Some(item_resolved(db, text, file, item, selection, text_len));
    }
    None
}

/// Builds the target of a declaration.
fn item_resolved(
    db: &RootDatabase,
    text: &str,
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
        detail: ResolvedDetail::Item {
            def,
            visibility: visibility(item.modifiers.visibility),
        },
        docs: docs_of(text, item.docs),
        selection,
    }
}

/// Returns the declared name and name span of an item, when it has one.
fn item_identity(item: &Item) -> Option<(DefKind, Symbol, Span)> {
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
fn item_at_key<'a>(ast: &'a Ast, key: &ItemKey) -> Option<&'a Item> {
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
        Imported::Item { key, .. } => {
            let parse = db.parse(key.file)?;
            let text = db.text(key.file)?;
            let item = item_at_key(&parse.ast, key)?;
            Some(item_resolved(
                db,
                text,
                key.file,
                item,
                selection,
                parse.text_len,
            ))
        }
        Imported::Module(module) => {
            module_resolved(db, module.package, module.path.segments(), selection)
        }
        Imported::Variant { enum_key, variant } => {
            let parse = db.parse(enum_key.file)?;
            let text = db.text(enum_key.file)?;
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
                detail: ResolvedDetail::Variant {
                    of: db.symbol_name(enum_key.name).to_owned(),
                },
                docs: docs_of(text, declared.docs),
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
        docs: None,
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

/// Returns the documentation comments written above a declaration.
fn docs_of(text: &str, docs: Option<Span>) -> Option<String> {
    let docs = docs?;
    let raw = text.get(docs.lo().to_u32() as usize..docs.hi().to_u32() as usize)?;
    Some(doc_text(raw))
}

/// Renders raw doc comments as the text a hover shows.
fn doc_text(raw: &str) -> String {
    let block = raw.trim_start().starts_with("/**");
    let mut lines = Vec::new();
    for line in raw.lines() {
        let mut line = line.trim();
        if block {
            line = line.strip_prefix("/**").unwrap_or(line);
            line = line.strip_suffix("*/").unwrap_or(line);
            line = line.strip_prefix('*').unwrap_or(line);
        } else {
            line = line
                .strip_prefix("///")
                .or_else(|| line.strip_prefix("//!"))
                .unwrap_or(line);
        }
        lines.push(line.trim().to_owned());
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Maps an AST visibility to the semantic one.
fn visibility(visibility: seal_ast::Visibility) -> Visibility {
    match visibility {
        seal_ast::Visibility::Private => Visibility::Private,
        seal_ast::Visibility::Internal => Visibility::Internal,
        seal_ast::Visibility::Public => Visibility::Public,
    }
}

/// Converts a compiler span into a file range.
fn span_range(span: Span) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}
