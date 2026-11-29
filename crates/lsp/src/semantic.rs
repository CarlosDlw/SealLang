//! The semantic token legend and its fixed indices.
//!
//! A client caches the legend for the session, so the order is part of the
//! protocol contract: a new type may only be appended, never inserted or
//! removed. The compiler crate produces editor-neutral kinds; this module maps
//! them to the positions the editor knows.

use lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use seal_ide::SemanticTokenKind;

/// The token types, in legend order.
pub(crate) const TOKEN_TYPES: [&str; 17] = [
    "namespace",
    "type",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "operator",
    "decorator",
];

/// The token modifiers, in legend order.
///
/// The order matches the bit positions [`seal_ide::TokenModifiers`] assigns, so
/// the wire value is the bit set itself.
pub(crate) const TOKEN_MODIFIERS: [&str; 9] = [
    "declaration",
    "definition",
    "readonly",
    "static",
    "deprecated",
    "defaultLibrary",
    "unsafe",
    "documentation",
    "modification",
];

/// Builds the legend the server advertises in `initialize`.
pub(crate) fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TOKEN_TYPES
            .iter()
            .map(|name| SemanticTokenType::new(name))
            .collect(),
        token_modifiers: TOKEN_MODIFIERS
            .iter()
            .map(|name| SemanticTokenModifier::new(name))
            .collect(),
    }
}

/// Returns the legend index of a token type.
pub(crate) fn token_type(kind: SemanticTokenKind) -> u32 {
    let index = match kind {
        SemanticTokenKind::Namespace => 0,
        SemanticTokenKind::Type => 1,
        SemanticTokenKind::TypeParameter => 2,
        SemanticTokenKind::Parameter => 3,
        SemanticTokenKind::Variable => 4,
        SemanticTokenKind::Property => 5,
        SemanticTokenKind::EnumMember => 6,
        SemanticTokenKind::Function => 7,
        SemanticTokenKind::Method => 8,
        SemanticTokenKind::Macro => 9,
        SemanticTokenKind::Keyword => 10,
        SemanticTokenKind::Modifier => 11,
        SemanticTokenKind::Comment => 12,
        SemanticTokenKind::String => 13,
        SemanticTokenKind::Number => 14,
        SemanticTokenKind::Operator => 15,
        SemanticTokenKind::Decorator => 16,
    };
    debug_assert_eq!(
        TOKEN_TYPES[usize::try_from(index).expect("the legend is small")],
        token_type_name(kind)
    );
    index
}

/// Returns the legend spelling of a token type.
fn token_type_name(kind: SemanticTokenKind) -> &'static str {
    match kind {
        SemanticTokenKind::Namespace => "namespace",
        SemanticTokenKind::Type => "type",
        SemanticTokenKind::TypeParameter => "typeParameter",
        SemanticTokenKind::Parameter => "parameter",
        SemanticTokenKind::Variable => "variable",
        SemanticTokenKind::Property => "property",
        SemanticTokenKind::EnumMember => "enumMember",
        SemanticTokenKind::Function => "function",
        SemanticTokenKind::Method => "method",
        SemanticTokenKind::Macro => "macro",
        SemanticTokenKind::Keyword => "keyword",
        SemanticTokenKind::Modifier => "modifier",
        SemanticTokenKind::Comment => "comment",
        SemanticTokenKind::String => "string",
        SemanticTokenKind::Number => "number",
        SemanticTokenKind::Operator => "operator",
        SemanticTokenKind::Decorator => "decorator",
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::SemanticTokenType;

    use super::{TOKEN_MODIFIERS, TOKEN_TYPES, legend, token_type};
    use seal_ide::{SemanticTokenKind, TokenModifiers};

    #[test]
    fn the_legend_has_one_name_per_kind() {
        assert_eq!(TOKEN_TYPES.len(), 17);
        assert_eq!(TOKEN_MODIFIERS.len(), 9);
        let legend = legend();
        assert_eq!(legend.token_types.len(), TOKEN_TYPES.len());
        assert_eq!(legend.token_modifiers.len(), TOKEN_MODIFIERS.len());
        for (index, name) in TOKEN_TYPES.iter().enumerate() {
            assert_eq!(legend.token_types[index], SemanticTokenType::new(name));
        }
    }

    #[test]
    fn every_kind_maps_to_a_distinct_index() {
        let mut indices: Vec<u32> = [
            SemanticTokenKind::Namespace,
            SemanticTokenKind::Type,
            SemanticTokenKind::TypeParameter,
            SemanticTokenKind::Parameter,
            SemanticTokenKind::Variable,
            SemanticTokenKind::Property,
            SemanticTokenKind::EnumMember,
            SemanticTokenKind::Function,
            SemanticTokenKind::Method,
            SemanticTokenKind::Macro,
            SemanticTokenKind::Keyword,
            SemanticTokenKind::Modifier,
            SemanticTokenKind::Comment,
            SemanticTokenKind::String,
            SemanticTokenKind::Number,
            SemanticTokenKind::Operator,
            SemanticTokenKind::Decorator,
        ]
        .into_iter()
        .map(token_type)
        .collect();
        indices.sort_unstable();
        indices.dedup();
        assert_eq!(indices.len(), TOKEN_TYPES.len());
    }

    #[test]
    fn modifier_bits_follow_the_legend_order() {
        assert_eq!(
            TokenModifiers::DECLARATION.bits(),
            1 << TOKEN_MODIFIERS
                .iter()
                .position(|name| *name == "declaration")
                .expect("declaration is in the legend")
        );
        assert_eq!(
            TokenModifiers::DEFAULT_LIBRARY.bits(),
            1 << TOKEN_MODIFIERS
                .iter()
                .position(|name| *name == "defaultLibrary")
                .expect("defaultLibrary is in the legend")
        );
    }
}
