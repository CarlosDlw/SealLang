use seal_ast::{Item, ItemId, ItemKind};
use seal_ide_db::Parse;
use seal_span::Span;
use seal_vfs::TextRange;

use crate::SymbolKind;

/// One entry of a file's outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSymbol {
    /// The name shown in the outline.
    pub name: String,
    /// Extra text shown next to the name.
    pub detail: Option<String>,
    /// What the symbol is.
    pub kind: SymbolKind,
    /// The range of the whole declaration.
    pub range: TextRange,
    /// The range the editor should select when the symbol is chosen.
    pub selection_range: TextRange,
    /// Nested symbols: the associated items of a trait or an implementation.
    ///
    /// Only those two owners nest, because their items belong to the owner's
    /// own surface. A field and a variant are reached through the type that
    /// holds them and keep their own symbol kind, so they stay out until the
    /// model names that relationship.
    pub children: Vec<DocumentSymbol>,
}

/// Builds the outline of one parsed file.
pub(crate) fn document_symbols(parse: &Parse, text: &str) -> Vec<DocumentSymbol> {
    let mut symbols = Vec::new();
    for &id in parse.ast.program().items() {
        if let Some(symbol) = document_symbol(parse, text, id) {
            symbols.push(symbol);
        }
    }
    symbols
}

fn document_symbol(parse: &Parse, text: &str, id: ItemId) -> Option<DocumentSymbol> {
    let item = parse.ast.item(id);
    let (name, selection_range, mut kind) = match &item.kind {
        ItemKind::Impl(_) => implementation_identity(parse, text, item),
        kind => describe(parse, kind)?,
    };
    let macro_detail = supermacro_detail(parse, text, item);
    if macro_detail.is_some() {
        kind = SymbolKind::Macro;
    }
    let range =
        TextRange::new(item.span.lo().to_u32(), item.span.hi().to_u32()).clamp(parse.text_len);
    debug_assert!(range.start <= selection_range.start);
    Some(DocumentSymbol {
        name,
        detail: macro_detail,
        kind,
        range,
        selection_range,
        children: members(parse, text, &item.kind),
    })
}

/// Returns the outline detail of a `@supermacro` declaration.
///
/// The detail is read from the written attribute and return type, because the
/// outline is built from the parse alone. It names the invocation form and the
/// grammar the body promises, which is what distinguishes a macro from the
/// function that implements it.
fn supermacro_detail(parse: &Parse, text: &str, item: &Item) -> Option<String> {
    let attribute = item
        .attributes
        .iter()
        .find(|attribute| parse.symbol_name(attribute.name) == "supermacro")?;
    let written = span_text(text, attribute.span).unwrap_or_default();
    let form = if written.contains("form = \"attribute\"") {
        "attribute"
    } else if written.contains("form = \"derive\"") {
        "derive"
    } else {
        "bang"
    };
    let mode = match &item.kind {
        ItemKind::Func(function) => function.ret.and_then(|ret| {
            let ty = span_text(text, parse.ast.ty(ret).span)?;
            let open = ty.find('<')?;
            let close = ty.rfind('>')?;
            (open < close).then(|| ty[open + 1..close].trim().to_owned())
        }),
        _ => None,
    };
    Some(match mode {
        Some(mode) => format!("supermacro · {form} · {mode}"),
        None => format!("supermacro · {form}"),
    })
}

/// Describes an implementation block, which has no name of its own.
///
/// The header names it, and the `impl` keyword is the range the editor selects,
/// which is exactly the range the block's hover answers for.
fn implementation_identity(
    parse: &Parse,
    text: &str,
    item: &Item,
) -> (String, TextRange, SymbolKind) {
    let start = item.span.lo().to_u32();
    let header = span_text(text, item.span).unwrap_or_default();
    let name = collapse_outline_name(header.split('{').next().unwrap_or_default());
    let selection = TextRange::new(start, start.saturating_add(4).min(parse.text_len));
    (name, selection, SymbolKind::Other)
}

/// Returns the text a span covers, when the span is inside `text`.
fn span_text(text: &str, span: Span) -> Option<&str> {
    text.get(span.lo().to_usize()..span.hi().to_usize())
}

/// Joins a declaration header into one line for the outline.
///
/// A header may span several lines, and the outline is a single row per entry,
/// so every run of whitespace becomes one space.
fn collapse_outline_name(header: &str) -> String {
    header.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the associated items a trait or an implementation declares.
///
/// The items come back in source order: the tree keeps one list per member
/// family, and declaration order is the order the outline promises.
fn members(parse: &Parse, text: &str, kind: &ItemKind) -> Vec<DocumentSymbol> {
    let mut ids: Vec<ItemId> = match kind {
        ItemKind::Trait(declaration) => declaration
            .methods
            .iter()
            .chain(&declaration.assoc_types)
            .chain(&declaration.assoc_consts)
            .copied()
            .collect(),
        ItemKind::Impl(declaration) => declaration
            .functions
            .iter()
            .chain(&declaration.assoc_types)
            .chain(&declaration.assoc_consts)
            .copied()
            .collect(),
        _ => return Vec::new(),
    };
    ids.sort_by_key(|id| parse.ast.item(*id).span.lo());
    ids.into_iter()
        .filter_map(|id| document_symbol(parse, text, id))
        .collect()
}

fn describe(parse: &Parse, kind: &ItemKind) -> Option<(String, TextRange, SymbolKind)> {
    let (name, span, kind) = match kind {
        ItemKind::Module(module) => {
            let name = module
                .path
                .iter()
                .map(|symbol| parse.symbol_name(*symbol))
                .collect::<Vec<_>>()
                .join("::");
            (name, module.path_span, SymbolKind::Module)
        }
        ItemKind::Func(function) => (
            parse.symbol_name(function.name).to_owned(),
            function.name_span,
            SymbolKind::Function,
        ),
        ItemKind::Const(constant) => (
            parse.symbol_name(constant.name).to_owned(),
            constant.name_span,
            SymbolKind::Constant,
        ),
        ItemKind::Static(stat) => (
            parse.symbol_name(stat.name).to_owned(),
            stat.name_span,
            SymbolKind::Constant,
        ),
        ItemKind::Struct(structure) => (
            parse.symbol_name(structure.name).to_owned(),
            structure.name_span,
            SymbolKind::Struct,
        ),
        ItemKind::Union(union) => (
            parse.symbol_name(union.name).to_owned(),
            union.name_span,
            SymbolKind::Struct,
        ),
        ItemKind::OpaqueType(opaque) => (
            parse.symbol_name(opaque.name).to_owned(),
            opaque.name_span,
            SymbolKind::TypeAlias,
        ),
        ItemKind::TypeAlias(alias) => (
            parse.symbol_name(alias.name).to_owned(),
            alias.name_span,
            SymbolKind::TypeAlias,
        ),
        ItemKind::Enum(enumeration) => (
            parse.symbol_name(enumeration.name).to_owned(),
            enumeration.name_span,
            SymbolKind::Enum,
        ),
        ItemKind::Trait(trait_decl) => (
            parse.symbol_name(trait_decl.name).to_owned(),
            trait_decl.name_span,
            SymbolKind::Interface,
        ),
        ItemKind::TraitMethod(method) => (
            parse.symbol_name(method.name).to_owned(),
            method.name_span,
            SymbolKind::Function,
        ),
        ItemKind::AssocTypeDecl(associated) => (
            parse.symbol_name(associated.name).to_owned(),
            associated.name_span,
            SymbolKind::TypeAlias,
        ),
        ItemKind::AssocConst(associated) => (
            parse.symbol_name(associated.name).to_owned(),
            associated.name_span,
            SymbolKind::Constant,
        ),
        ItemKind::ExternFunc(function) => (
            parse.symbol_name(function.name).to_owned(),
            function.name_span,
            SymbolKind::Function,
        ),
        ItemKind::ExternStatic(stat) => (
            parse.symbol_name(stat.name).to_owned(),
            stat.name_span,
            SymbolKind::Constant,
        ),
        ItemKind::Macro(declaration) => (
            parse.symbol_name(declaration.name).to_owned(),
            declaration.name_span,
            SymbolKind::Macro,
        ),
        ItemKind::Impl(_)
        | ItemKind::Use(_)
        | ItemKind::ExternBlock(_)
        | ItemKind::MacroCall(_)
        | ItemKind::Error => return None,
    };
    let selection = TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(parse.text_len);
    Some((name, selection, kind))
}
