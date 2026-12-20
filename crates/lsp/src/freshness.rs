//! Freshness stamps and the single gate that validates every result.
//!
//! A response or cache entry is valid only for the document and analysis state
//! its task started from. The gate compares that stamp with the current state
//! and decides whether to accept the result, retry it once, report that the
//! content changed, or honour an explicit client cancellation.

use seal_ide::AnalysisStamp;
use seal_vfs::FileId;

/// The identity of one document state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DocumentStamp {
    /// The file the document belongs to.
    pub(crate) file: FileId,
    /// The client's document version, when an overlay exists.
    pub(crate) version: Option<i32>,
    /// A fingerprint of the document text.
    pub(crate) text: u64,
    /// The generation of the document's open lifecycle and state.
    pub(crate) open_generation: u64,
}

impl DocumentStamp {
    /// Builds the stamp of one current document state.
    pub(crate) fn new(
        file: FileId,
        version: Option<i32>,
        text: Option<&str>,
        open_generation: u64,
    ) -> Self {
        Self {
            file,
            version,
            text: fingerprint(text),
            open_generation,
        }
    }
}

/// The document and analysis state a task result describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FreshnessStamp {
    /// The document state the task read.
    pub(crate) document: DocumentStamp,
    /// The analysis state the task read.
    pub(crate) analysis: AnalysisStamp,
    /// The checker-result epoch the task read.
    ///
    /// Checker diagnostics live outside the host view database, so a checker
    /// result changing does not move [`AnalysisStamp`]. Without this field a
    /// task that combined an older checker list could pass the gate after the
    /// checker updated.
    pub(crate) checker_epoch: u64,
}

/// What the freshness gate says about one result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GateDecision {
    /// The result still describes the current state.
    Accept,
    /// The state moved; run the task once more from the current state.
    Retry,
    /// The state moved and the retry is spent; answer `ContentModified`.
    ContentModified,
    /// The client explicitly cancelled the request; answer `RequestCancelled`.
    Cancelled,
}

/// The single final gate of one result.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FreshnessGate {
    expected: FreshnessStamp,
    attempts: u32,
    cancelled: bool,
    retryable: bool,
}

impl FreshnessGate {
    /// Creates a gate for a result computed from `expected`.
    pub(crate) fn new(
        expected: FreshnessStamp,
        attempts: u32,
        cancelled: bool,
        retryable: bool,
    ) -> Self {
        Self {
            expected,
            attempts,
            cancelled,
            retryable,
        }
    }

    /// Decides whether the result is valid for `current`.
    pub(crate) fn decide(&self, current: &FreshnessStamp) -> GateDecision {
        if self.cancelled {
            return GateDecision::Cancelled;
        }
        if self.expected == *current {
            return GateDecision::Accept;
        }
        if self.retryable && self.attempts == 0 {
            GateDecision::Retry
        } else {
            GateDecision::ContentModified
        }
    }
}

/// Returns a stable fingerprint of the document text.
pub(crate) fn fingerprint(text: Option<&str>) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    match text {
        Some(text) => {
            hash ^= 1;
            hash = hash.wrapping_mul(PRIME);
            for byte in text.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(PRIME);
            }
            hash ^= text.len() as u64;
            hash = hash.wrapping_mul(PRIME);
        }
        None => {
            hash ^= 2;
            hash = hash.wrapping_mul(PRIME);
        }
    }
    hash
}

/// Returns the token cache id of one stamped token array.
pub(crate) fn token_result_id(stamp: &FreshnessStamp) -> String {
    let version = stamp
        .document
        .version
        .map_or_else(|| "n".to_owned(), |version| version.to_string());
    format!(
        "t1:{}:{}:{}:{}:{}:{}:{:016x}:{}",
        stamp.analysis.revision,
        stamp.analysis.project_generation,
        stamp.analysis.view_generation,
        stamp.checker_epoch,
        stamp.document.file.as_u128(),
        stamp.document.open_generation,
        stamp.document.text,
        version
    )
}

/// Returns the pull diagnostic result id of one stamped report.
pub(crate) fn pull_result_id(stamp: &FreshnessStamp, digest: u64) -> String {
    format!("{}:p1:{digest:016x}", token_result_id(stamp))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use seal_ide::AnalysisStamp;
    use seal_vfs::FileId;

    use super::{
        DocumentStamp, FreshnessGate, FreshnessStamp, GateDecision, fingerprint, pull_result_id,
        token_result_id,
    };

    fn stamp(revision: u64, version: i32, text: &str, open_generation: u64) -> FreshnessStamp {
        FreshnessStamp {
            document: DocumentStamp::new(
                FileId::synthetic(0),
                Some(version),
                Some(text),
                open_generation,
            ),
            analysis: AnalysisStamp {
                revision,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        }
    }

    #[test]
    fn a_matching_stamp_is_accepted() {
        let expected = stamp(1, 1, "abc", 1);
        let gate = FreshnessGate::new(expected, 0, false, true);
        assert_eq!(gate.decide(&expected), GateDecision::Accept);
    }

    #[test]
    fn a_stale_result_retries_once_then_reports_content_modified() {
        let expected = stamp(1, 1, "abc", 1);
        let current = stamp(2, 2, "abcd", 1);
        let first = FreshnessGate::new(expected, 0, false, true);
        assert_eq!(first.decide(&current), GateDecision::Retry);
        let second = FreshnessGate::new(expected, 1, false, true);
        assert_eq!(second.decide(&current), GateDecision::ContentModified);
        let no_retry = FreshnessGate::new(expected, 0, false, false);
        assert_eq!(no_retry.decide(&current), GateDecision::ContentModified);
    }

    #[test]
    fn explicit_cancellation_wins_over_staleness() {
        let expected = stamp(1, 1, "abc", 1);
        let current = stamp(2, 2, "abcd", 2);
        let gate = FreshnessGate::new(expected, 0, true, true);
        assert_eq!(gate.decide(&current), GateDecision::Cancelled);
        assert_eq!(gate.decide(&expected), GateDecision::Cancelled);
    }

    #[test]
    fn stale_or_cancelled_results_never_populate_a_cache() {
        let expected = stamp(1, 1, "abc", 1);
        let mut cache: HashMap<u64, &str> = HashMap::new();
        for gate in [
            FreshnessGate::new(expected, 0, false, true),
            FreshnessGate::new(expected, 1, false, true),
            FreshnessGate::new(expected, 0, true, true),
        ] {
            let current = stamp(2, 2, "new", 1);
            match gate.decide(&current) {
                GateDecision::Accept => {
                    cache.insert(1, "value");
                }
                GateDecision::Retry | GateDecision::ContentModified | GateDecision::Cancelled => {}
            }
        }
        assert!(cache.is_empty());
        let fresh = FreshnessGate::new(expected, 0, false, true);
        if fresh.decide(&expected) == GateDecision::Accept {
            cache.insert(1, "value");
        }
        assert_eq!(cache.get(&1), Some(&"value"));
    }

    #[test]
    fn fingerprints_distinguish_texts_and_absent_text() {
        assert_eq!(fingerprint(Some("abc")), fingerprint(Some("abc")));
        assert_ne!(fingerprint(Some("abc")), fingerprint(Some("abd")));
        assert_ne!(fingerprint(Some("")), fingerprint(None));
    }

    #[test]
    fn result_ids_include_the_stamp() {
        let first = stamp(1, 1, "abc", 1);
        let second = stamp(2, 1, "abc", 1);
        assert_ne!(token_result_id(&first), token_result_id(&second));
        assert_ne!(
            token_result_id(&first),
            token_result_id(&stamp(1, 2, "abc", 1))
        );
        assert_ne!(
            token_result_id(&first),
            token_result_id(&stamp(1, 1, "abd", 1))
        );
        assert_ne!(
            token_result_id(&first),
            token_result_id(&stamp(1, 1, "abc", 2))
        );
        let mut checked = first;
        checked.checker_epoch = 1;
        assert_ne!(token_result_id(&first), token_result_id(&checked));
        assert!(pull_result_id(&first, 7).starts_with(&token_result_id(&first)));
    }
}
