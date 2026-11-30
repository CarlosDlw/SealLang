//! Protocol projection for editor-neutral inlay hints.
//!
//! The IDE computes a complete whole-file list. This module applies the
//! requested range and the current category configuration, then converts the
//! surviving hints to protocol positions in the negotiated encoding.

use lsp_types::{
    InlayHint as LspInlayHint, InlayHintKind as LspInlayHintKind, InlayHintLabel, InlayHintTooltip,
};
use seal_ide::{InlayHint, InlayHintCategory};
use seal_vfs::{LineIndex, PositionEncoding, TextRange};

use crate::config::InlayHintsConfig;

/// Returns whether a category is enabled by the current configuration.
fn enabled(category: InlayHintCategory, config: &InlayHintsConfig) -> bool {
    config.enable
        && match category {
            InlayHintCategory::Type => config.type_hints,
            InlayHintCategory::Parameter => config.parameter_hints,
            InlayHintCategory::Generic => config.generic_hints,
            InlayHintCategory::Return => config.return_type_hints,
        }
}

/// Converts the hints inside `request` and allowed by `config`.
///
/// The range is half-open: a hint exactly at its end belongs to the next
/// request, which is what keeps adjacent viewport requests disjoint.
pub(crate) fn response(
    index: &LineIndex,
    encoding: PositionEncoding,
    request: TextRange,
    hints: &[InlayHint],
    config: &InlayHintsConfig,
) -> Vec<LspInlayHint> {
    hints
        .iter()
        .filter(|hint| hint.offset >= request.start && hint.offset < request.end)
        .filter(|hint| enabled(hint.category, config))
        .map(|hint| convert(index, encoding, hint))
        .collect()
}

/// Converts one hint, preserving its read-only shape and padding.
fn convert(index: &LineIndex, encoding: PositionEncoding, hint: &InlayHint) -> LspInlayHint {
    LspInlayHint {
        position: crate::convert::position(index, hint.offset, encoding),
        label: InlayHintLabel::String(hint.label.clone()),
        kind: Some(match hint.kind {
            seal_ide::InlayHintKind::Type => LspInlayHintKind::TYPE,
            seal_ide::InlayHintKind::Parameter => LspInlayHintKind::PARAMETER,
        }),
        text_edits: None,
        tooltip: hint.tooltip.clone().map(InlayHintTooltip::String),
        padding_left: Some(hint.padding_left),
        padding_right: Some(hint.padding_right),
        data: None,
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::InlayHintKind as LspInlayHintKind;
    use seal_ide::{InlayHint, InlayHintCategory, InlayHintKind};
    use seal_vfs::{LineIndex, PositionEncoding, TextRange};

    use super::{enabled, response};
    use crate::config::InlayHintsConfig;

    fn hint(offset: u32, category: InlayHintCategory) -> InlayHint {
        InlayHint {
            offset,
            label: "x".to_owned(),
            category,
            kind: if category == InlayHintCategory::Parameter {
                InlayHintKind::Parameter
            } else {
                InlayHintKind::Type
            },
            padding_left: false,
            padding_right: false,
            tooltip: None,
        }
    }

    #[test]
    fn categories_follow_the_master_switch() {
        let mut config = InlayHintsConfig::default();
        assert!(enabled(InlayHintCategory::Type, &config));
        config.type_hints = false;
        assert!(!enabled(InlayHintCategory::Type, &config));
        assert!(enabled(InlayHintCategory::Parameter, &config));
        config.enable = false;
        assert!(!enabled(InlayHintCategory::Parameter, &config));
    }

    #[test]
    fn the_requested_range_is_half_open() {
        let hints = vec![
            hint(1, InlayHintCategory::Type),
            hint(2, InlayHintCategory::Type),
            hint(3, InlayHintCategory::Parameter),
        ];
        let index = LineIndex::new(std::sync::Arc::from("abc")).expect("the index builds");
        let converted = response(
            &index,
            PositionEncoding::Utf8,
            TextRange::new(1, 3),
            &hints,
            &InlayHintsConfig::default(),
        );
        assert_eq!(converted.len(), 2);
        assert_eq!(converted[1].kind, Some(LspInlayHintKind::TYPE));
        let all = response(
            &index,
            PositionEncoding::Utf8,
            TextRange::new(1, 4),
            &hints,
            &InlayHintsConfig::default(),
        );
        assert_eq!(all.len(), 3);
        assert_eq!(all[2].kind, Some(LspInlayHintKind::PARAMETER));
    }
}
