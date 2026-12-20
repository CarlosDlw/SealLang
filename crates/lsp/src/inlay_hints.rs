//! Protocol projection for editor-neutral inlay hints.
//!
//! The IDE computes a complete whole-file list. This module caches that list
//! per file revision, then applies the requested range and the current category
//! configuration, and converts the surviving hints to protocol positions in the
//! negotiated encoding.
//!
//! The cache stores the unfiltered facts for one revision: filtering is a pure
//! projection, so overlapping viewport requests see the same list and a
//! configuration change never invalidates the analysis.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use lsp_types::{
    InlayHint as LspInlayHint, InlayHintKind as LspInlayHintKind, InlayHintLabel, InlayHintTooltip,
};
use seal_ide::{InlayHint, InlayHintCategory, InlayHints};
use seal_lsp_rpc::RequestId;
use seal_metrics::{Counter, increment};
use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange};

use crate::budget::{Budget, INLAY_HINT_MAX_COUNT, INLAY_HINT_TOTAL_MAX_BYTES, truncate_text};
use crate::config::InlayHintsConfig;
use crate::freshness::FreshnessStamp;
use crate::prepared::PreparedMessage;

/// The most hint bytes the server keeps across every cached file.
pub(crate) const MAX_HINT_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// How many files that are no longer open may keep a cached list.
pub(crate) const MAX_CLOSED_HINT_FILES: usize = 16;

/// The cached whole-file list of one file revision.
struct CacheEntry {
    /// The stamped document and analysis state the list describes.
    stamp: FreshnessStamp,
    /// The unfiltered hints, shared with the response that stored them.
    hints: Arc<InlayHints>,
}

/// The counters `seal/status` reports for the hint cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InlayHintCacheStats {
    /// How many files have a cached list.
    pub(crate) files: usize,
    /// How many bytes the cached lists occupy.
    pub(crate) bytes: usize,
    /// How many requests were answered from the cache.
    pub(crate) hits: u64,
}

/// The stamp-bound whole-file hint cache.
///
/// An entry is served only for its exact document and analysis stamp.
/// Insertion order is the eviction order; a hit moves the file to the back,
/// so a file the editor keeps requesting survives a stream of closed ones.
#[derive(Default)]
pub(crate) struct InlayHintCache {
    entries: HashMap<FileId, CacheEntry>,
    order: VecDeque<FileId>,
    bytes: usize,
    hits: u64,
}

impl InlayHintCache {
    /// Returns the cached list for exactly this stamp.
    pub(crate) fn get(&mut self, file: FileId, stamp: &FreshnessStamp) -> Option<Arc<InlayHints>> {
        let entry = self.entries.get(&file)?;
        if entry.stamp != *stamp {
            return None;
        }
        let hints = Arc::clone(&entry.hints);
        self.order.retain(|cached| *cached != file);
        self.order.push_back(file);
        self.hits += 1;
        Some(hints)
    }

    /// Stores one complete stamped state, replacing any older entry for the file.
    pub(crate) fn insert(
        &mut self,
        file: FileId,
        stamp: FreshnessStamp,
        hints: Arc<InlayHints>,
        is_open: impl Fn(FileId) -> bool,
    ) {
        self.remove(file);
        self.bytes += hint_bytes(&hints);
        self.entries.insert(file, CacheEntry { stamp, hints });
        self.order.push_back(file);
        self.evict(is_open);
    }

    /// Drops one file's cached list.
    pub(crate) fn remove(&mut self, file: FileId) {
        if let Some(entry) = self.entries.remove(&file) {
            self.bytes -= hint_bytes(&entry.hints);
        }
        self.order.retain(|cached| *cached != file);
    }

    /// Drops every cached list.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Returns the size and hit counters.
    pub(crate) fn stats(&self) -> InlayHintCacheStats {
        InlayHintCacheStats {
            files: self.entries.len(),
            bytes: self.bytes,
            hits: self.hits,
        }
    }

    /// Evicts entries until both cache limits hold.
    fn evict(&mut self, is_open: impl Fn(FileId) -> bool) {
        while self.bytes > MAX_HINT_CACHE_BYTES {
            let Some(file) = self.order.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&file) {
                self.bytes -= hint_bytes(&entry.hints);
            }
        }
        loop {
            let closed = self.entries.keys().filter(|file| !is_open(**file)).count();
            if closed <= MAX_CLOSED_HINT_FILES {
                break;
            }
            let Some(position) = self.order.iter().position(|file| !is_open(*file)) else {
                break;
            };
            let Some(file) = self.order.remove(position) else {
                break;
            };
            if let Some(entry) = self.entries.remove(&file) {
                self.bytes -= hint_bytes(&entry.hints);
            }
        }
    }
}

/// Estimates the bytes a cached list occupies, including its label storage.
fn hint_bytes(hints: &InlayHints) -> usize {
    let hints_bytes = hints.hints.capacity() * std::mem::size_of::<InlayHint>();
    hints_bytes
        + hints
            .hints
            .iter()
            .map(|hint| {
                hint.label.capacity()
                    + hint
                        .tooltip
                        .as_ref()
                        .map_or(0, |tooltip| tooltip.capacity())
            })
            .sum::<usize>()
}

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

/// Converts and counts an inlay-hint answer in tests.
#[cfg(test)]
pub(crate) fn response(
    index: &LineIndex,
    encoding: PositionEncoding,
    request: TextRange,
    hints: &InlayHints,
    config: &InlayHintsConfig,
) -> Vec<LspInlayHint> {
    let (hints, truncated) = response_budgeted(index, encoding, request, hints, config);
    if truncated {
        increment(Counter::InlayHintTruncations);
    }
    hints
}

/// A prepared inlay-hint answer and its hint count.
pub(crate) struct PreparedInlayHints {
    /// The serialized response.
    pub(crate) message: PreparedMessage,
    /// Number of hints kept after filtering and caps.
    pub(crate) count: u64,
}

/// Converts and serializes one inlay-hint answer under the payload caps.
pub(crate) fn prepare_response(
    id: RequestId,
    index: &LineIndex,
    encoding: PositionEncoding,
    request: TextRange,
    hints: &InlayHints,
    config: &InlayHintsConfig,
) -> Result<PreparedInlayHints, serde_json::Error> {
    let (converted, truncated) = response_budgeted(index, encoding, request, hints, config);
    if truncated {
        increment(Counter::InlayHintTruncations);
    }
    let count = converted.len() as u64;
    let message = PreparedMessage::result(id, converted)?;
    Ok(PreparedInlayHints { message, count })
}

/// Converts the hints inside the count and byte budgets.
fn response_budgeted(
    index: &LineIndex,
    encoding: PositionEncoding,
    request: TextRange,
    hints: &InlayHints,
    config: &InlayHintsConfig,
) -> (Vec<LspInlayHint>, bool) {
    let mut budget = Budget::new(INLAY_HINT_TOTAL_MAX_BYTES, INLAY_HINT_MAX_COUNT);
    let mut converted = Vec::new();
    let mut truncated = false;
    let enabled_categories = [
        enabled(InlayHintCategory::Type, config),
        enabled(InlayHintCategory::Parameter, config),
        enabled(InlayHintCategory::Generic, config),
        enabled(InlayHintCategory::Return, config),
    ];
    for hint in hints.viewport(request, enabled_categories) {
        seal_cancel::checkpoint();
        if budget.remaining_items() == 0 {
            truncated = true;
            break;
        }
        let label_bytes = hint.label.len() + hint.tooltip.as_ref().map_or(0, String::len);
        if !budget.take(label_bytes.saturating_add(96)) {
            truncated = true;
            break;
        }
        let (hint, shortened) = convert_bounded(index, encoding, hint);
        truncated |= shortened;
        converted.push(hint);
    }
    if budget.truncated() {
        truncated = true;
    }
    (converted, truncated)
}

/// Converts one hint with bounded label and tooltip text.
fn convert_bounded(
    index: &LineIndex,
    encoding: PositionEncoding,
    hint: &InlayHint,
) -> (LspInlayHint, bool) {
    let (label, label_truncated) = truncate_text(&hint.label, 8 * 1024, "…");
    let (tooltip, tooltip_truncated) = match &hint.tooltip {
        Some(tooltip) => {
            let (bounded, shortened) = truncate_text(tooltip, 8 * 1024, "…");
            (Some(bounded), shortened)
        }
        None => (None, false),
    };
    let converted = LspInlayHint {
        position: crate::convert::position(index, hint.offset, encoding),
        label: InlayHintLabel::String(label),
        kind: Some(match hint.kind {
            seal_ide::InlayHintKind::Type => LspInlayHintKind::TYPE,
            seal_ide::InlayHintKind::Parameter => LspInlayHintKind::PARAMETER,
        }),
        text_edits: None,
        tooltip: tooltip.map(InlayHintTooltip::String),
        padding_left: Some(hint.padding_left),
        padding_right: Some(hint.padding_right),
        data: None,
    };
    (converted, label_truncated || tooltip_truncated)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{
        InlayHintKind as LspInlayHintKind, InlayHintLabel as LspInlayHintLabel,
        InlayHintTooltip as LspInlayHintTooltip,
    };
    use seal_ide::{InlayHint, InlayHintCategory, InlayHintKind, InlayHints};
    use seal_vfs::{
        Change, ChangeBatch, FileId, LineIndex, PositionEncoding, TextRange, Vfs, VfsPath,
    };

    use super::{InlayHintCache, MAX_CLOSED_HINT_FILES, MAX_HINT_CACHE_BYTES, enabled, response};
    use crate::config::InlayHintsConfig;
    use crate::freshness::{DocumentStamp, FreshnessStamp};
    use seal_ide::AnalysisStamp;

    fn stamp(file: FileId, revision: u64, text_len: usize) -> FreshnessStamp {
        FreshnessStamp {
            document: DocumentStamp {
                file,
                version: None,
                text: text_len as u64,
                open_generation: 0,
            },
            analysis: AnalysisStamp {
                revision,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        }
    }

    fn open_files(count: usize) -> Vec<FileId> {
        let vfs = Vfs::new();
        let mut batch = ChangeBatch::new();
        let paths: Vec<VfsPath> = (0..count)
            .map(|index| VfsPath::parse(format!("/ws/file{index}.sl")).expect("the path parses"))
            .collect();
        for path in &paths {
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("func f() {}\n"),
                version: 1,
            });
        }
        let change = vfs.apply(&batch);
        paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the path is registered"))
            .collect()
    }

    fn hints_with_label(label: String) -> Arc<InlayHints> {
        Arc::new(InlayHints::new(
            vec![InlayHint {
                offset: 0,
                label,
                category: InlayHintCategory::Type,
                kind: InlayHintKind::Type,
                padding_left: false,
                padding_right: false,
                tooltip: None,
            }],
            true,
        ))
    }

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
        let hints = InlayHints::new(
            vec![
                hint(1, InlayHintCategory::Type),
                hint(2, InlayHintCategory::Type),
                hint(3, InlayHintCategory::Parameter),
            ],
            true,
        );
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

    #[test]
    fn a_cache_hit_requires_the_exact_revision_and_text_length() {
        let files = open_files(1);
        let file = files[0];
        let mut cache = InlayHintCache::default();
        assert!(cache.get(file, &stamp(file, 3, 12)).is_none());

        cache.insert(
            file,
            stamp(file, 3, 12),
            hints_with_label(": i32".to_owned()),
            |_| true,
        );
        assert!(cache.get(file, &stamp(file, 3, 12)).is_some());
        assert_eq!(cache.stats().hits, 1);
        assert!(
            cache.get(file, &stamp(file, 4, 12)).is_none(),
            "a newer revision misses"
        );
        assert!(
            cache.get(file, &stamp(file, 3, 13)).is_none(),
            "a new length misses"
        );
        assert_eq!(cache.stats().hits, 1, "only a hit is counted");
    }

    #[test]
    fn an_entry_is_replaced_when_its_revision_changes() {
        let files = open_files(1);
        let file = files[0];
        let mut cache = InlayHintCache::default();
        cache.insert(
            file,
            stamp(file, 1, 4),
            hints_with_label(": i32".to_owned()),
            |_| true,
        );
        cache.insert(
            file,
            stamp(file, 2, 4),
            hints_with_label(": str".to_owned()),
            |_| true,
        );
        assert_eq!(cache.stats().files, 1);
        let hints = cache
            .get(file, &stamp(file, 2, 4))
            .expect("the new revision is served");
        assert_eq!(hints.hints[0].label, ": str");
        assert!(cache.get(file, &stamp(file, 1, 4)).is_none());
    }

    #[test]
    fn removing_and_clearing_release_the_bytes() {
        let files = open_files(2);
        let mut cache = InlayHintCache::default();
        cache.insert(
            files[0],
            stamp(files[0], 1, 4),
            hints_with_label(": i32".to_owned()),
            |_| true,
        );
        cache.insert(
            files[1],
            stamp(files[1], 1, 4),
            hints_with_label(": i32".to_owned()),
            |_| true,
        );
        assert!(cache.stats().bytes > 0);
        cache.remove(files[0]);
        assert_eq!(cache.stats().files, 1);
        cache.clear();
        assert_eq!(cache.stats(), super::InlayHintCacheStats::default());
    }

    #[test]
    fn the_byte_cap_evicts_in_insertion_order() {
        let files = open_files(3);
        let payload = "x".repeat(MAX_HINT_CACHE_BYTES / 2);
        let mut cache = InlayHintCache::default();
        for file in &files {
            cache.insert(
                *file,
                stamp(*file, 1, 4),
                hints_with_label(payload.clone()),
                |_| true,
            );
        }
        let stats = cache.stats();
        assert!(stats.bytes <= MAX_HINT_CACHE_BYTES, "{stats:?}");
        assert!(stats.files < files.len(), "{stats:?}");
        assert!(
            cache.get(files[0], &stamp(files[0], 1, 4)).is_none(),
            "the oldest entry is evicted first"
        );
        assert!(cache.get(files[2], &stamp(files[2], 1, 4)).is_some());
    }

    #[test]
    fn only_sixteen_closed_files_keep_a_list() {
        let files = open_files(MAX_CLOSED_HINT_FILES + 4);
        let mut cache = InlayHintCache::default();
        for file in &files {
            cache.insert(
                *file,
                stamp(*file, 1, 4),
                hints_with_label(": i32".to_owned()),
                |_| false,
            );
        }
        assert_eq!(cache.stats().files, MAX_CLOSED_HINT_FILES);
        assert!(cache.get(files[0], &stamp(files[0], 1, 4)).is_none());

        let mut open = InlayHintCache::default();
        for file in &files {
            open.insert(
                *file,
                stamp(*file, 1, 4),
                hints_with_label(": i32".to_owned()),
                |_| true,
            );
        }
        assert_eq!(open.stats().files, files.len(), "open files are kept");
    }

    #[test]
    fn oversized_hint_lists_and_strings_are_bounded() {
        let index = LineIndex::new(std::sync::Arc::from("abc")).expect("the index builds");
        let hints = InlayHints::new(
            (0..super::INLAY_HINT_MAX_COUNT + 50)
                .map(|_| hint(0, InlayHintCategory::Type))
                .collect::<Vec<_>>(),
            true,
        );
        let converted = response(
            &index,
            PositionEncoding::Utf8,
            TextRange::new(0, 1),
            &hints,
            &InlayHintsConfig::default(),
        );
        assert_eq!(converted.len(), super::INLAY_HINT_MAX_COUNT);

        let mut huge = hint(0, InlayHintCategory::Type);
        huge.label = "l".repeat(20_000);
        huge.tooltip = Some("t".repeat(20_000));
        let huge = InlayHints::new(vec![huge], true);
        let converted = response(
            &index,
            PositionEncoding::Utf8,
            TextRange::new(0, 1),
            &huge,
            &InlayHintsConfig::default(),
        );
        assert_eq!(converted.len(), 1);
        let LspInlayHintLabel::String(label) = &converted[0].label else {
            panic!("labels are plain strings");
        };
        assert!(label.len() <= 8 * 1024);
        let Some(LspInlayHintTooltip::String(tooltip)) = &converted[0].tooltip else {
            panic!("tooltip is present");
        };
        assert!(tooltip.len() <= 8 * 1024);

        let bulky = InlayHints::new(
            (0..50)
                .map(|_| {
                    let mut hint = hint(0, InlayHintCategory::Type);
                    hint.label = "l".repeat(60_000);
                    hint
                })
                .collect::<Vec<_>>(),
            true,
        );
        let converted = response(
            &index,
            PositionEncoding::Utf8,
            TextRange::new(0, 1),
            &bulky,
            &InlayHintsConfig::default(),
        );
        assert!(converted.len() < bulky.hints.len());
        assert!(!converted.is_empty());
    }

    #[test]
    fn a_hit_moves_the_file_ahead_of_older_entries() {
        let files = open_files(MAX_CLOSED_HINT_FILES + 2);
        let mut cache = InlayHintCache::default();
        for file in files.iter().take(MAX_CLOSED_HINT_FILES) {
            cache.insert(
                *file,
                stamp(*file, 1, 4),
                hints_with_label(": i32".to_owned()),
                |_| false,
            );
        }
        let _ = cache
            .get(files[0], &stamp(files[0], 1, 4))
            .expect("the first entry is cached");
        cache.insert(
            files[MAX_CLOSED_HINT_FILES],
            stamp(files[MAX_CLOSED_HINT_FILES], 1, 4),
            hints_with_label(": i32".to_owned()),
            |_| false,
        );
        assert!(
            cache.get(files[0], &stamp(files[0], 1, 4)).is_some(),
            "a recently used entry is not the first eviction"
        );
        assert!(cache.get(files[1], &stamp(files[1], 1, 4)).is_none());
    }
}
