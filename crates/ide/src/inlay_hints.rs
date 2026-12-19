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
use seal_vfs::TextRange;

use crate::CancellationToken;

/// A complete inlay-hint result for one revision.
#[derive(Clone, Debug, Default)]
pub struct InlayHints {
    /// Hints in deterministic source order.
    pub hints: Vec<InlayHint>,
    /// Whether the package facts used to build the hints were complete.
    pub complete: bool,
    /// File-level offset index used to answer viewport requests without a
    /// linear scan of the complete list.
    index: InlayHintIndex,
}

impl PartialEq for InlayHints {
    fn eq(&self, other: &Self) -> bool {
        self.hints == other.hints && self.complete == other.complete
    }
}

impl Eq for InlayHints {}

impl InlayHints {
    /// Creates an indexed hint result from an offset-sorted hint list.
    pub fn new(hints: Vec<InlayHint>, complete: bool) -> Self {
        let index = InlayHintIndex::build(&hints);
        Self {
            hints,
            complete,
            index,
        }
    }

    /// Iterates the hints inside `range` whose categories are enabled.
    ///
    /// The index binary-searches each enabled category's sorted offsets and
    /// merges the four category streams in source order. A viewport request
    /// therefore costs O(log n + k) for the `k` hints it returns, even when
    /// most categories are disabled.
    pub fn viewport(&self, range: TextRange, enabled: [bool; 4]) -> InlayHintViewport<'_> {
        self.index.viewport(&self.hints, range, enabled)
    }
}

/// Per-category sorted positions into the hint list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InlayHintIndex {
    by_category: [Vec<u32>; 4],
}

impl InlayHintIndex {
    fn build(hints: &[InlayHint]) -> Self {
        let mut by_category: [Vec<u32>; 4] = Default::default();
        for (index, hint) in hints.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            by_category[hint.category.rank() as usize].push(index);
        }
        Self { by_category }
    }

    fn viewport<'a>(
        &'a self,
        hints: &'a [InlayHint],
        range: TextRange,
        enabled: [bool; 4],
    ) -> InlayHintViewport<'a> {
        let mut positions = [0usize; 4];
        let mut ends = [0usize; 4];
        for (category, list) in self.by_category.iter().enumerate() {
            if !enabled[category] || range.start >= range.end {
                continue;
            }
            positions[category] = list.partition_point(|&index| {
                hints
                    .get(index as usize)
                    .is_some_and(|hint| hint.offset < range.start)
            });
            ends[category] = positions[category]
                + list[positions[category]..].partition_point(|&index| {
                    hints
                        .get(index as usize)
                        .is_some_and(|hint| hint.offset < range.end)
                });
        }
        InlayHintViewport {
            hints,
            categories: &self.by_category,
            positions,
            ends,
            enabled,
        }
    }
}

/// Iterator over the hints of one viewport, in source order.
pub struct InlayHintViewport<'a> {
    hints: &'a [InlayHint],
    categories: &'a [Vec<u32>; 4],
    positions: [usize; 4],
    ends: [usize; 4],
    enabled: [bool; 4],
}

impl<'a> Iterator for InlayHintViewport<'a> {
    type Item = &'a InlayHint;

    fn next(&mut self) -> Option<Self::Item> {
        let mut chosen: Option<(usize, u32)> = None;
        for category in 0..4 {
            if !self.enabled[category] || self.positions[category] >= self.ends[category] {
                continue;
            }
            let index = self.categories[category][self.positions[category]];
            let Some(candidate) = self.hints.get(index as usize) else {
                continue;
            };
            let take = match chosen {
                None => true,
                Some((best_category, best_index)) => {
                    let ordering = compare_hints(candidate, &self.hints[best_index as usize]);
                    ordering == std::cmp::Ordering::Less
                        || (ordering == std::cmp::Ordering::Equal && category < best_category)
                }
            };
            if take {
                chosen = Some((category, index));
            }
        }
        let (category, index) = chosen?;
        self.positions[category] += 1;
        self.hints.get(index as usize)
    }
}

/// Compares hints in the stable source order.
fn compare_hints(left: &InlayHint, right: &InlayHint) -> std::cmp::Ordering {
    left.offset
        .cmp(&right.offset)
        .then_with(|| left.category.rank().cmp(&right.category.rank()))
        .then_with(|| left.label.cmp(&right.label))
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

    Ok(InlayHints::new(hints, true))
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
    use seal_vfs::TextRange;

    use super::{InlayHint, InlayHintCategory, InlayHintKind, InlayHints, clean_label};

    fn hint(offset: u32, category: InlayHintCategory, label: &str) -> InlayHint {
        InlayHint {
            offset,
            label: label.to_owned(),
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
    fn viewport_handles_empty_full_and_partial_ranges() {
        let hints = InlayHints::new(
            vec![
                hint(0, InlayHintCategory::Return, "r"),
                hint(5, InlayHintCategory::Parameter, "p"),
                hint(5, InlayHintCategory::Type, "t"),
                hint(12, InlayHintCategory::Generic, "g"),
            ],
            true,
        );
        let all = [true; 4];
        assert_eq!(
            hints
                .viewport(TextRange::new(0, 20), all)
                .map(|hint| hint.label.as_str())
                .collect::<Vec<_>>(),
            vec!["r", "t", "p", "g"]
        );
        assert_eq!(
            hints.viewport(TextRange::new(3, 3), all).count(),
            0,
            "an empty range yields nothing"
        );
        assert_eq!(
            hints.viewport(TextRange::new(100, 200), all).count(),
            0,
            "a range after the last hint yields nothing"
        );
        assert_eq!(
            hints
                .viewport(TextRange::new(5, 12), all)
                .map(|hint| hint.label.as_str())
                .collect::<Vec<_>>(),
            vec!["t", "p"],
            "the range is half-open"
        );
        let only_types = [true, false, false, false];
        assert_eq!(
            hints
                .viewport(TextRange::new(0, 20), only_types)
                .map(|hint| hint.label.as_str())
                .collect::<Vec<_>>(),
            vec!["t"]
        );
        let none = [false; 4];
        assert_eq!(hints.viewport(TextRange::new(0, 20), none).count(), 0);
    }

    #[test]
    fn viewport_order_matches_a_filtered_sorted_scan() {
        let mut hints = Vec::new();
        for index in 0..200u32 {
            let offset = (index % 37) * 3;
            let category = match index % 4 {
                0 => InlayHintCategory::Type,
                1 => InlayHintCategory::Parameter,
                2 => InlayHintCategory::Generic,
                _ => InlayHintCategory::Return,
            };
            hints.push(hint(offset, category, &format!("h{index}")));
        }
        hints.sort_by(|left, right| {
            left.offset
                .cmp(&right.offset)
                .then_with(|| left.category.rank().cmp(&right.category.rank()))
                .then_with(|| left.label.cmp(&right.label))
        });
        let hints = InlayHints::new(hints, true);
        for (start, end, enabled) in [
            (0, 100, [true; 4]),
            (10, 50, [true; 4]),
            (7, 8, [true; 4]),
            (0, 100, [false, true, false, true]),
            (20, 21, [true, false, false, false]),
        ] {
            let expected: Vec<&str> = hints
                .hints
                .iter()
                .filter(|hint| {
                    hint.offset >= start
                        && hint.offset < end
                        && enabled[hint.category.rank() as usize]
                })
                .map(|hint| hint.label.as_str())
                .collect();
            let actual: Vec<&str> = hints
                .viewport(TextRange::new(start, end), enabled)
                .map(|hint| hint.label.as_str())
                .collect();
            assert_eq!(actual, expected, "range {start}..{end}");
        }
    }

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
