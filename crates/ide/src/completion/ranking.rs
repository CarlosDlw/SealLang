//! Filtering, ranking, deduplication, and the item cap.

use std::collections::HashSet;

use seal_ide_db::DeclKey;
use seal_vfs::TextRange;

use crate::{Cancellable, CancellationToken, Cancelled};

use super::{
    CompletionInsert, CompletionItem, CompletionKind, CompletionLabelDetail, CompletionOrigin,
    CompletionTarget, CompletionTextEdit,
};

/// A source bucket. Lower values rank first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Bucket {
    Local,
    Field,
    Method,
    Associated,
    Import,
    Module,
    Prelude,
    Builtin,
    Variant,
    Keyword,
    Snippet,
    AutoImport,
}

impl Bucket {
    /// Returns the two-digit source rank.
    const fn code(self) -> u8 {
        match self {
            Self::Local => 0,
            Self::Field => 10,
            Self::Method => 11,
            Self::Associated => 12,
            Self::Import => 20,
            Self::Module => 21,
            Self::Prelude => 22,
            Self::Builtin => 23,
            Self::Variant => 24,
            Self::Keyword => 30,
            Self::Snippet => 40,
            Self::AutoImport => 50,
        }
    }
}

/// One unranked candidate from a source collector.
#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub(crate) label: String,
    pub(crate) kind: CompletionKind,
    pub(crate) bucket: Bucket,
    pub(crate) depth: usize,
    pub(crate) detail: Option<String>,
    pub(crate) label_detail: Option<CompletionLabelDetail>,
    pub(crate) documentation: Option<String>,
    pub(crate) insert: CompletionInsert,
    pub(crate) filter_text: String,
    pub(crate) deprecated: bool,
    pub(crate) additional_edits: Vec<CompletionTextEdit>,
    pub(crate) target: Option<CompletionTarget>,
    pub(crate) origin: CompletionOrigin,
    pub(crate) dedupe_scope: Option<String>,
    pub(crate) decl_key: Option<DeclKey>,
}

impl Candidate {
    pub(crate) fn new(
        label: impl Into<String>,
        kind: CompletionKind,
        bucket: Bucket,
        origin: CompletionOrigin,
    ) -> Self {
        let label = label.into();
        Self {
            filter_text: label.clone(),
            insert: CompletionInsert::Text(label.clone()),
            label,
            kind,
            bucket,
            depth: 0,
            detail: None,
            label_detail: None,
            documentation: None,
            deprecated: false,
            additional_edits: Vec::new(),
            target: None,
            origin,
            dedupe_scope: None,
            decl_key: None,
        }
    }

    pub(crate) fn with_insert(mut self, insert: CompletionInsert) -> Self {
        self.insert = insert;
        self
    }

    pub(crate) fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub(crate) fn with_label_detail(mut self, detail: CompletionLabelDetail) -> Self {
        self.label_detail = Some(detail);
        self
    }

    pub(crate) fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.dedupe_scope = Some(scope.into());
        self
    }

    pub(crate) fn with_depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub(crate) fn with_deprecated(mut self, deprecated: bool) -> Self {
        self.deprecated = deprecated;
        self
    }

    /// Records the declaration this candidate describes, for metadata and
    /// resolve.
    pub(crate) fn with_key(mut self, key: DeclKey) -> Self {
        self.decl_key = Some(key);
        self
    }

    /// Adds one edit that must accompany the accepted item.
    pub(crate) fn with_additional_edit(mut self, edit: CompletionTextEdit) -> Self {
        self.additional_edits.push(edit);
        self
    }

    /// Turns a callable item's insertion into a call snippet.
    ///
    /// A function, a method, and a builtin are written as calls in the
    /// positions that accept a call, so accepting one completes the argument
    /// list. A path's separator prefix stays in front of the name.
    pub(crate) fn push_call_snippet(&mut self) {
        if !matches!(
            self.kind,
            CompletionKind::Function | CompletionKind::Method | CompletionKind::Builtin
        ) {
            return;
        }
        self.insert =
            CompletionInsert::Snippet(format!("{}($0)", escape_snippet(self.insert.text())));
    }
}

/// Escapes the characters a snippet body gives meaning to.
///
/// Every dynamic part of a snippet is a language identifier, which cannot
/// contain these characters, but escaping at the boundary keeps the contract
/// independent of that lexical guarantee.
pub(crate) fn escape_snippet(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '$' | '}') {
            output.push('\\');
        }
        output.push(character);
    }
    output
}

/// The number of candidates between two cancellation checks.
const CHECK_STRIDE: usize = 256;

/// Ranks the candidates and applies the prefix and item cap.
///
/// Enrichment can read a declaration's syntax and docs, so it runs only for the
/// candidates that survive the prefix filter, the deduplication, and the item
/// cap. Without that order a large module pays for signatures the response
/// never carries. The final order is still the total key: `sortText`, label,
/// detail, kind, and insert text.
///
/// The deadline is soft: an expired one keeps the candidates ranked so far and
/// marks the result incomplete. An explicit client cancellation returns
/// [`Cancelled::Requested`] so the server sends no response.
pub(crate) fn rank(
    candidates: Vec<Candidate>,
    prefix: &str,
    replace: TextRange,
    max_items: usize,
    candidates_truncated: bool,
    cancel: &CancellationToken,
    mut enrich: impl FnMut(&mut Candidate),
) -> Cancellable<(Vec<CompletionItem>, bool)> {
    let mut ranked = Vec::with_capacity(candidates.len());
    let mut interrupted = false;
    for (index, candidate) in candidates.into_iter().enumerate() {
        if index % CHECK_STRIDE == 0
            && let Some(reason) = cancel.reason()
        {
            match reason {
                Cancelled::Deadline if !cancel.hard_deadline_expired() => {
                    interrupted = true;
                    break;
                }
                reason => return Err(reason),
            }
        }
        let Some(score) = match_score(&candidate.filter_text, prefix) else {
            continue;
        };
        let sort_text = sort_text(&candidate, score);
        ranked.push((sort_text, candidate));
    }
    ranked.sort_by(|(left_sort, left), (right_sort, right)| {
        left_sort
            .cmp(right_sort)
            .then_with(|| left.label.cmp(&right.label))
    });

    let mut seen = HashSet::new();
    let mut kept = Vec::with_capacity(ranked.len().min(max_items));
    for (sort_text, candidate) in ranked {
        let key = (
            candidate.label.clone(),
            candidate.kind,
            candidate.insert.text().to_owned(),
        );
        if !seen.insert(key) {
            continue;
        }
        kept.push((sort_text, candidate));
    }

    let truncated = kept.len() > max_items;
    kept.truncate(max_items);
    for (_, candidate) in &mut kept {
        enrich(candidate);
    }
    kept.sort_by(|(left_sort, left), (right_sort, right)| {
        left_sort
            .cmp(right_sort)
            .then_with(|| left.label.cmp(&right.label))
            .then_with(|| left.detail.cmp(&right.detail))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.insert.text().cmp(right.insert.text()))
    });

    let items = kept
        .into_iter()
        .map(|(sort_text, candidate)| CompletionItem {
            label: candidate.label,
            kind: candidate.kind,
            detail: candidate.detail,
            label_detail: candidate.label_detail,
            documentation: candidate.documentation,
            insert: candidate.insert,
            replace,
            sort_text,
            filter_text: candidate.filter_text,
            deprecated: candidate.deprecated,
            additional_edits: candidate.additional_edits,
            target: candidate.target,
            origin: candidate.origin,
        })
        .collect();
    Ok((items, candidates_truncated || truncated || interrupted))
}

/// Returns the ranking text of one candidate.
fn sort_text(candidate: &Candidate, score: u8) -> String {
    let bucket = match candidate.bucket {
        Bucket::Local => format!(
            "00{:02}",
            99u8.saturating_sub(candidate.depth.min(99) as u8)
        ),
        bucket => format!("{:02}", bucket.code()),
    };
    let mut text = String::with_capacity(bucket.len() + 1 + candidate.label.len());
    text.push_str(&bucket);
    text.push(char::from(b'0' + score));
    text.extend(candidate.label.chars().flat_map(char::to_lowercase));
    text
}

/// Scores `text` against `prefix`.
///
/// `0` is an exact case-sensitive prefix, `1` a case-insensitive prefix, `2` a
/// subsequence whose characters all start a word, and `3` any other
/// subsequence.
fn match_score(text: &str, prefix: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(0);
    }
    if text.starts_with(prefix) {
        return Some(0);
    }
    if starts_with_ignore_case(text, prefix) {
        return Some(1);
    }
    let mut target = prefix.chars();
    let mut wanted = target.next()?;
    let mut previous: Option<char> = None;
    let mut all_boundaries = true;
    for character in text.chars() {
        if chars_equal(character, wanted) {
            let boundary = previous.is_none_or(|previous| {
                !previous.is_alphanumeric() || (character.is_uppercase() && previous.is_lowercase())
            });
            all_boundaries &= boundary;
            match target.next() {
                Some(next) => wanted = next,
                None => return Some(if all_boundaries { 2 } else { 3 }),
            }
        }
        previous = Some(character);
    }
    None
}

/// Returns whether `text` starts with `prefix`, ignoring case.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    let mut text = text.chars();
    prefix
        .chars()
        .all(|wanted| text.next().is_some_and(|found| chars_equal(found, wanted)))
}

/// Compares two characters case-insensitively.
fn chars_equal(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}

#[cfg(test)]
mod tests {
    use seal_vfs::TextRange;

    use super::{Bucket, Candidate, escape_snippet, match_score, rank};
    use crate::{CancellationToken, CompletionKind, CompletionOrigin};

    #[test]
    fn snippet_dynamic_parts_are_escaped() {
        assert_eq!(escape_snippet("name"), "name");
        assert_eq!(escape_snippet("a$b}c\\d"), "a\\$b\\}c\\\\d");
    }

    #[test]
    fn enrichment_runs_only_for_matching_candidates() {
        let mut enriched = 0;
        let (items, _) = rank(
            vec![
                candidate("call", Bucket::Import),
                candidate("other", Bucket::Local),
            ],
            "cal",
            TextRange::new(0, 3),
            500,
            false,
            &CancellationToken::new(),
            |_| enriched += 1,
        )
        .expect("ranking succeeds");
        assert_eq!(items.len(), 1);
        assert_eq!(enriched, 1);
    }

    fn candidate(label: &str, bucket: Bucket) -> Candidate {
        Candidate::new(
            label,
            CompletionKind::Function,
            bucket,
            CompletionOrigin::CurrentFile,
        )
    }

    #[test]
    fn prefixes_outrank_subsequences() {
        assert_eq!(match_score("calculate", "cal"), Some(0));
        assert_eq!(match_score("Calculate", "cal"), Some(1));
        assert_eq!(match_score("calculate", "clc"), Some(3));
        assert_eq!(match_score("calculate", "xyz"), None);
    }

    #[test]
    fn ranking_is_locality_first_and_deterministic() {
        let candidates = vec![
            candidate("call", Bucket::Import),
            candidate("calculate", Bucket::Local),
        ];
        let (items, incomplete) = rank(
            candidates,
            "cal",
            TextRange::new(0, 3),
            500,
            false,
            &CancellationToken::new(),
            |_| {},
        )
        .expect("ranking succeeds");
        assert!(!incomplete);
        assert_eq!(items[0].label, "calculate");
        assert_eq!(items[1].label, "call");
        assert!(items[0].sort_text < items[1].sort_text);
    }

    #[test]
    fn the_item_cap_marks_the_result_incomplete() {
        let candidates = vec![candidate("a", Bucket::Local), candidate("b", Bucket::Local)];
        let (items, incomplete) = rank(
            candidates,
            "",
            TextRange::new(0, 0),
            1,
            false,
            &CancellationToken::new(),
            |_| {},
        )
        .expect("ranking succeeds");
        assert_eq!(items.len(), 1);
        assert!(incomplete);
    }

    #[test]
    fn duplicates_with_the_same_label_and_kind_are_collapsed() {
        let mut first = candidate("same", Bucket::Local);
        first.dedupe_scope = Some("first".to_owned());
        let mut second = candidate("same", Bucket::Local);
        second.dedupe_scope = Some("second".to_owned());
        let (items, _) = rank(
            vec![first, second],
            "",
            TextRange::new(0, 0),
            500,
            false,
            &CancellationToken::new(),
            |_| {},
        )
        .expect("ranking succeeds");
        assert_eq!(items.len(), 1);
    }
}
