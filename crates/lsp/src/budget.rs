//! Shared byte, item, and deadline accounting for protocol payloads.
//!
//! Every conversion loop checks the same budget before allocating or cloning
//! output data. The accounting uses saturating arithmetic, so an oversized
//! untrusted input can never wrap the counters into a false acceptance.

use std::time::Instant;

/// Maximum serialized bytes of a hover response value.
pub(crate) const HOVER_MAX_BYTES: usize = 100 * 1024;
/// Maximum bytes of one completion item label.
pub(crate) const COMPLETION_LABEL_MAX_BYTES: usize = 1024;
/// Maximum bytes of one completion item documentation string.
pub(crate) const COMPLETION_DOCS_MAX_BYTES: usize = 8 * 1024;
/// Maximum total bytes of one completion response.
pub(crate) const COMPLETION_TOTAL_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Maximum signatures in one signature-help response.
pub(crate) const SIGNATURE_MAX_COUNT: usize = 64;
/// Maximum bytes of one signature documentation string.
pub(crate) const SIGNATURE_DOCS_MAX_BYTES: usize = 8 * 1024;
/// Maximum total bytes of one signature-help response.
pub(crate) const SIGNATURE_TOTAL_MAX_BYTES: usize = 1024 * 1024;
/// Maximum quick fixes in one code-action response.
pub(crate) const CODE_ACTION_MAX_COUNT: usize = 256;
/// Maximum total bytes of one code-action response.
pub(crate) const CODE_ACTION_TOTAL_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Maximum bytes of one diagnostic message.
pub(crate) const DIAGNOSTIC_MESSAGE_MAX_BYTES: usize = 8 * 1024;
/// Maximum related-information entries per diagnostic.
pub(crate) const DIAGNOSTIC_RELATED_MAX_COUNT: usize = 16;
/// Maximum bytes of one related-information message.
pub(crate) const DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES: usize = 1024;
/// Maximum estimated bytes of one diagnostic, including tags and data.
pub(crate) const DIAGNOSTIC_ITEM_MAX_BYTES: usize = 32 * 1024;
/// Maximum serialized diagnostic bytes published for one file.
pub(crate) const DIAGNOSTIC_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum semantic tokens in one result.
pub(crate) const SEMANTIC_TOKEN_MAX_COUNT: usize = 500_000;
/// Maximum estimated wire bytes of one semantic-token result.
pub(crate) const SEMANTIC_TOKEN_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum inlay hints in one response.
pub(crate) const INLAY_HINT_MAX_COUNT: usize = 8192;
/// Maximum total bytes of one inlay-hint response.
pub(crate) const INLAY_HINT_TOTAL_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum items in a symbols, folding, selection, or expansion response.
pub(crate) const STRUCTURAL_MAX_ITEMS: usize = 4096;
/// Maximum total bytes of a symbols, folding, selection, or expansion response.
pub(crate) const STRUCTURAL_TOTAL_MAX_BYTES: usize = 2 * 1024 * 1024;

/// One budget shared by conversion and serialization loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Budget {
    max_bytes: usize,
    max_items: usize,
    used_bytes: usize,
    used_items: usize,
    deadline: Option<Instant>,
    truncated: bool,
    omitted: usize,
}

impl Budget {
    /// Creates a budget bounded by bytes and item count.
    ///
    /// The active cancellation deadline, when one exists, becomes the budget's
    /// deadline so conversion and serialization observe the same limit.
    pub(crate) fn new(max_bytes: usize, max_items: usize) -> Self {
        Self {
            max_bytes,
            max_items,
            used_bytes: 0,
            used_items: 0,
            deadline: seal_cancel::active_deadline(),
            truncated: false,
            omitted: 0,
        }
    }

    /// Creates a budget with bytes, items, and an absolute deadline.
    #[cfg(test)]
    pub(crate) fn with_deadline(max_bytes: usize, max_items: usize, deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            ..Self::new(max_bytes, max_items)
        }
    }

    /// Returns the item limit.
    #[cfg(test)]
    pub(crate) fn max_items(&self) -> usize {
        self.max_items
    }

    /// Returns the bytes accepted so far.
    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    /// Returns the items accepted so far.
    #[cfg(test)]
    pub(crate) fn used_items(&self) -> usize {
        self.used_items
    }

    /// Returns the bytes still available.
    pub(crate) fn remaining_bytes(&self) -> usize {
        self.max_bytes.saturating_sub(self.used_bytes)
    }

    /// Returns the items still available.
    pub(crate) fn remaining_items(&self) -> usize {
        self.max_items.saturating_sub(self.used_items)
    }

    /// Returns whether the deadline exists and has elapsed.
    pub(crate) fn deadline_expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
            || seal_cancel::active_deadline().is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// Returns whether no item can be admitted.
    #[cfg(test)]
    pub(crate) fn exhausted(&self) -> bool {
        self.remaining_items() == 0 || self.remaining_bytes() == 0 || self.deadline_expired()
    }

    /// Reserves `bytes` and one item without modifying the budget.
    pub(crate) fn can_take(&self, bytes: usize) -> bool {
        seal_cancel::checkpoint();
        self.remaining_items() > 0 && bytes <= self.remaining_bytes() && !self.deadline_expired()
    }

    /// Reserves `bytes` and one item when both fit.
    pub(crate) fn take(&mut self, bytes: usize) -> bool {
        seal_cancel::checkpoint();
        if !self.can_take(bytes) {
            return false;
        }
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.used_items = self.used_items.saturating_add(1);
        true
    }

    /// Reserves `bytes` without consuming an item slot.
    #[cfg(test)]
    pub(crate) fn take_bytes(&mut self, bytes: usize) -> bool {
        if bytes > self.remaining_bytes() || self.deadline_expired() {
            self.truncated = true;
            return false;
        }
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        true
    }

    /// Marks the budget as truncated by an omitted item or shortened field.
    pub(crate) fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Records one omitted item.
    pub(crate) fn mark_omitted(&mut self) {
        self.truncated = true;
        self.omitted = self.omitted.saturating_add(1);
    }

    /// Returns whether anything was truncated or omitted.
    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }

    /// Returns how many items were omitted.
    #[cfg(test)]
    pub(crate) fn omitted(&self) -> usize {
        self.omitted
    }
}

/// Deterministic UTF-8 truncation with an explicit marker.
///
/// The returned string never exceeds `limit` bytes. When it is shortened, a
/// marker is appended inside the limit and `truncated` is `true`.
pub(crate) fn truncate_text(text: &str, limit: usize, marker: &str) -> (String, bool) {
    if text.len() <= limit {
        return (text.to_owned(), false);
    }
    if limit == 0 {
        return (String::new(), true);
    }
    let marker = if marker.len() > limit { "" } else { marker };
    let mut budget = limit.saturating_sub(marker.len());
    while budget > 0 && !text.is_char_boundary(budget) {
        budget -= 1;
    }
    let mut output = String::with_capacity(budget + marker.len());
    output.push_str(&text[..budget]);
    output.push_str(marker);
    (output, true)
}

/// Appends a line or continuation within `limit`, preserving UTF-8 boundaries.
///
/// Returns whether the whole piece fit. A caller that needs a truncation
/// marker reserves its bytes before calling this helper.
pub(crate) fn append_bounded(output: &mut String, piece: &str, limit: usize) -> bool {
    if output.len() + piece.len() <= limit {
        output.push_str(piece);
        return true;
    }
    let available = limit.saturating_sub(output.len());
    let mut end = available;
    while end > 0 && !piece.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&piece[..end]);
    false
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Budget, append_bounded, truncate_text};

    #[test]
    fn boundary_arithmetic_is_exact_and_saturating() {
        let mut budget = Budget::new(10, 2);
        assert!(budget.take(4));
        assert_eq!(budget.remaining_bytes(), 6);
        assert_eq!(budget.remaining_items(), 1);
        assert!(budget.take(6));
        assert_eq!(budget.remaining_bytes(), 0);
        assert!(!budget.take(1));
        assert_eq!(budget.used_bytes(), 10);
        assert_eq!(budget.used_items(), 2);

        let mut tiny = Budget::new(3, 1);
        assert!(!tiny.take(4));
        assert!(!tiny.take(usize::MAX));
        assert_eq!(tiny.used_bytes(), 0);
        assert!(tiny.take(3));
        assert!(!tiny.take(0));
        assert_eq!(tiny.max_items(), 1);
        assert!(!tiny.take_bytes(1));
        tiny.mark_omitted();
        assert_eq!(tiny.omitted(), 1);
        assert!(tiny.truncated());
    }

    #[test]
    fn deadline_budget_stops_immediately_after_expiry() {
        let past = Instant::now() - Duration::from_millis(1);
        let mut budget = Budget::with_deadline(64, 4, past);
        assert!(budget.deadline_expired());
        assert!(!budget.take(1));
        assert!(budget.exhausted());

        let future = Instant::now() + Duration::from_secs(60);
        let mut budget = Budget::with_deadline(64, 4, future);
        assert!(!budget.deadline_expired());
        assert!(budget.take(1));
    }

    #[test]
    fn truncation_stays_within_the_limit_and_marks_the_shortening() {
        let text = "abcdef";
        let (exact, truncated) = truncate_text(text, 6, "…");
        assert_eq!(exact, "abcdef");
        assert!(!truncated);
        let (short, truncated) = truncate_text(text, 5, "…");
        assert!(short.len() <= 5);
        assert!(short.ends_with('…'));
        assert_eq!(short, "ab…");
        assert!(truncated);
        let (empty, truncated) = truncate_text(text, 0, "…");
        assert!(empty.is_empty());
        assert!(truncated);
        let (small, truncated) = truncate_text("abc", 2, "… marker");
        assert!(small.len() <= 2);
        assert!(truncated);
    }

    #[test]
    fn utf8_truncation_never_splits_a_character() {
        let (value, truncated) = truncate_text("aé😀", 4, "…");
        assert!(value.len() <= 4);
        assert!(value.is_char_boundary(value.len()));
        assert!(truncated);
        let mut output = String::from("é");
        assert!(!append_bounded(&mut output, "😀xyz", 5));
        assert!(output.len() <= 5);
        assert!(std::str::from_utf8(output.as_bytes()).is_ok());
    }

    #[test]
    fn bounded_truncation_and_append_preserve_limits_for_every_boundary() {
        let pieces = ["a", "é", "😀", "中", "x", "\n"];
        let marker = "\n… (truncated)";
        for limit in 0..72 {
            for length in 0..48 {
                let mut text = String::new();
                let mut index = 0usize;
                while text.len() < length {
                    text.push_str(pieces[index % pieces.len()]);
                    index += 1;
                }
                let (bounded, truncated) = truncate_text(&text, limit, marker);
                assert!(bounded.len() <= limit, "{limit} {length}");
                assert!(std::str::from_utf8(bounded.as_bytes()).is_ok());
                if text.len() <= limit {
                    assert_eq!(bounded, text);
                    assert!(!truncated);
                } else {
                    assert!(truncated);
                    if marker.len() <= limit {
                        assert!(bounded.ends_with(marker));
                    }
                }

                let mut appended = String::new();
                for piece in pieces {
                    let previous = appended.len();
                    let fit = append_bounded(&mut appended, piece, limit);
                    assert!(appended.len() <= limit);
                    assert!(std::str::from_utf8(appended.as_bytes()).is_ok());
                    if fit {
                        assert_eq!(appended.len(), previous + piece.len());
                    } else {
                        assert_eq!(appended.len(), previous);
                    }
                }
            }
        }
    }
}
