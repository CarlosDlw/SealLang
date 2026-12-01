use seal_ast::{ItemId, ItemKind};
use seal_ide_db::Parse;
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
    /// Nested symbols. Empty until nested outlines are implemented.
    pub children: Vec<DocumentSymbol>,
}

/// Builds the outline of one parsed file.
pub(crate) fn document_symbols(parse: &Parse) -> Vec<DocumentSymbol> {
    let mut symbols = Vec::new();
    for &id in parse.ast.program().items() {
        if let Some(symbol) = document_symbol(parse, id) {
            symbols.push(symbol);
        }
    }
    symbols
}

fn document_symbol(parse: &Parse, id: ItemId) -> Option<DocumentSymbol> {
    let item = parse.ast.item(id);
    let (name, selection_range, kind) = describe(parse, &item.kind)?;
    let range =
        TextRange::new(item.span.lo().to_u32(), item.span.hi().to_u32()).clamp(parse.text_len);
    Some(DocumentSymbol {
        name,
        detail: None,
        kind,
        range,
        selection_range,
        children: Vec::new(),
    })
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
