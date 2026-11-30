//! Editor-neutral inlay hints for inferred source facts.
//!
//! Hints are values: byte offsets, labels, a category, protocol padding, and an
//! optional tooltip. The server converts them to protocol positions and filters
//! them by the requested range. No compiler identity or protocol type appears
//! here.

mod generics;
mod parameters;
mod returns;
mod types;

use seal_ide_db::SemanticSnapshot;

use crate::CancellationToken;

/// A complete inlay-hint result for one revision.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlayHints {
    /// Hints in deterministic source order.
    pub hints: Vec<InlayHint>,
    /// Whether the package facts used to build the hints were complete.
    pub complete: bool,
}

/// One editor-neutral inlay hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlayHint {
    /// The UTF-8 byte offset where the hint is inserted.
    pub offset: u32,
    /// The single-line label, including its category marker.
    pub label: String,
    /// The hint category used for filtering.
    pub category: InlayHintCategory,
    /// The protocol kind the category maps to.
    pub kind: InlayHintKind,
    /// Whether the client should add a space before the label.
    pub padding_left: bool,
    /// Whether the client should add a space after the label.
    pub padding_right: bool,
    /// Optional explanatory text, rendered as plain text.
    pub tooltip: Option<String>,
}

/// The four filterable hint categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InlayHintCategory {
    /// An inferred binding or closure-parameter type.
    Type,
    /// A parameter name before a call argument.
    Parameter,
    /// Inferred generic arguments at a call.
    Generic,
    /// An inferred non-unit return type.
    Return,
}

impl InlayHintCategory {
    /// Returns the stable order used when two hints share an offset.
    pub(crate) const fn rank(self) -> u8 {
        match self {
            Self::Type => 0,
            Self::Parameter => 1,
            Self::Generic => 2,
            Self::Return => 3,
        }
    }
}

/// The protocol-facing kind of an inlay hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlayHintKind {
    /// A type-like hint.
    Type,
    /// A parameter-name hint.
    Parameter,
}

/// The maximum number of hints returned for one file.
const MAX_HINTS: usize = 10_000;

/// The maximum label length for type, generic, and return hints, in UTF-16 code
/// units, matching the VS Code default presentation limit.
const MAX_LABEL: usize = 43;

/// The maximum label length for a parameter hint, in UTF-16 code units.
const MAX_PARAMETER_LABEL: usize = 32;

/// Builds all hints for a complete snapshot and the file's text.
pub(crate) fn build(
    snapshot: &SemanticSnapshot,
    text: &str,
    cancel: &CancellationToken,
) -> crate::Cancellable<InlayHints> {
    let mut hints = Vec::new();
    hints.extend(types::hints(snapshot.file.locals(), cancel)?);
    hints.extend(parameters::hints(snapshot, text, cancel)?);
    hints.extend(generics::hints(snapshot, cancel)?);
    hints.extend(returns::hints(snapshot.file.returns(), cancel)?);
    cancel.check()?;

    let text_len = u32::try_from(text.len()).unwrap_or(u32::MAX);
    hints.retain(|hint| hint.offset <= text_len && !hint.label.is_empty());
    hints.sort_by(|left, right| {
        left.offset
            .cmp(&right.offset)
            .then_with(|| left.category.rank().cmp(&right.category.rank()))
            .then_with(|| left.label.cmp(&right.label))
    });
    hints.dedup_by(|left, right| left.offset == right.offset && left.label == right.label);
    hints.truncate(MAX_HINTS);

    Ok(InlayHints {
        hints,
        complete: true,
    })
}

/// Cleans a label and accepts it only when it fits `max` UTF-16 units.
pub(super) fn clean_label(label: String, max: usize) -> Option<String> {
    let mut clean = String::with_capacity(label.len());
    for character in label.chars() {
        clean.push(
            if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                character
            },
        );
    }
    let clean = clean.trim().to_owned();
    (!clean.is_empty() && clean.encode_utf16().count() <= max).then_some(clean)
}

/// Pushes a hint with the standard empty tooltip.
pub(super) fn push(
    hints: &mut Vec<InlayHint>,
    offset: u32,
    label: String,
    category: InlayHintCategory,
    kind: InlayHintKind,
    padding_left: bool,
    padding_right: bool,
) {
    hints.push(InlayHint {
        offset,
        label,
        category,
        kind,
        padding_left,
        padding_right,
        tooltip: None,
    });
}

/// Returns the maximum label length for a category.
pub(super) const fn max_label(category: InlayHintCategory) -> usize {
    match category {
        InlayHintCategory::Parameter => MAX_PARAMETER_LABEL,
        InlayHintCategory::Type | InlayHintCategory::Generic | InlayHintCategory::Return => {
            MAX_LABEL
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InlayHintCategory, clean_label};

    #[test]
    fn labels_are_single_line_and_bounded() {
        assert_eq!(
            clean_label("a\nb\tc".to_owned(), 10).as_deref(),
            Some("a b c")
        );
        assert_eq!(
            clean_label("  value  ".to_owned(), 10).as_deref(),
            Some("value")
        );
        assert_eq!(
            clean_label("a\u{2028}b".to_owned(), 10).as_deref(),
            Some("a b")
        );
        assert_eq!(clean_label("x".repeat(44), 43), None);
    }

    #[test]
    fn categories_have_a_stable_order() {
        assert!(InlayHintCategory::Type < InlayHintCategory::Parameter);
        assert!(InlayHintCategory::Parameter < InlayHintCategory::Generic);
        assert!(InlayHintCategory::Generic < InlayHintCategory::Return);
    }
}
