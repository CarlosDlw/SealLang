//! Document synchronization: validated open, incremental change, and close.
//!
//! The client's text is untrusted. Limits are checked before text is copied or
//! a buffer allocated, a range that splits a character is rejected, and a
//! change for a document the server never opened is ignored. A malformed
//! notification never corrupts the stored text: edits are applied to an
//! off-to-the-side buffer and only committed when the whole batch is valid.
//!
//! `didSave` carries text only as a hint. The overlay already holds the text the
//! editor shows, and a save does not change the document version, so the save
//! notification does not rewrite the overlay.

use std::fmt;
use std::sync::Arc;

use lsp_types::DidChangeTextDocumentParams;
use seal_vfs::{
    Change, ChangeBatch, LineIndexError, PositionEncoding, TextBuffer, TextRange, VfsPath,
};

use crate::document_state::{DocumentEntry, DocumentState, DocumentTable};
use crate::limits::SyncLimits;

/// A document notification that cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncError {
    /// The URI is not a `file:` URI or cannot be parsed.
    UnsupportedUri,
    /// The document was never opened.
    UnknownDocument,
    /// A change range is outside the document or splits a character.
    BadEdit,
    /// The resulting document exceeds [`SyncLimits::max_document_bytes`].
    DocumentTooLarge,
    /// Opening the document would exceed [`SyncLimits::max_open_documents`].
    TooManyDocuments,
    /// Open overlays would exceed [`SyncLimits::max_total_overlay_bytes`].
    OverlayBudgetExceeded,
    /// A notification carries more than [`SyncLimits::max_changes_per_notification`].
    TooManyChanges,
    /// A notification's change text exceeds [`SyncLimits::max_change_bytes_per_notification`].
    ChangeTooLarge,
    /// The client version is not newer than the version already applied.
    StaleVersion,
    /// The document is desynchronized and only a full replacement recovers it.
    Desynchronized,
    /// The document was rejected for exceeding limits and only a fitting full
    /// replacement recovers it.
    RejectedTooLarge,
}

impl SyncError {
    /// Returns the failure state this error moves the document to, or `None`
    /// when the error does not change the document state.
    pub(crate) const fn failure_state(&self) -> Option<DocumentState> {
        match self {
            Self::UnsupportedUri | Self::UnknownDocument => None,
            Self::BadEdit
            | Self::TooManyChanges
            | Self::ChangeTooLarge
            | Self::StaleVersion
            | Self::Desynchronized => Some(DocumentState::Desynchronized),
            Self::DocumentTooLarge
            | Self::TooManyDocuments
            | Self::OverlayBudgetExceeded
            | Self::RejectedTooLarge => Some(DocumentState::RejectedTooLarge),
        }
    }
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedUri => f.write_str("document URI is not a supported file URI"),
            Self::UnknownDocument => f.write_str("document is not open"),
            Self::BadEdit => f.write_str("document change is not a valid edit"),
            Self::DocumentTooLarge => f.write_str("document exceeds the maximum size"),
            Self::TooManyDocuments => f.write_str("too many open documents"),
            Self::OverlayBudgetExceeded => {
                f.write_str("open documents exceed the overlay byte budget")
            }
            Self::TooManyChanges => {
                f.write_str("document change notification has too many changes")
            }
            Self::ChangeTooLarge => {
                f.write_str("document change notification exceeds the byte budget")
            }
            Self::StaleVersion => {
                f.write_str("document version is not newer than the open version")
            }
            Self::Desynchronized => {
                f.write_str("document is desynchronized; send a full-text change or reopen it")
            }
            Self::RejectedTooLarge => f.write_str(
                "document was rejected for exceeding limits; send a fitting full-text change or \
                 reopen it",
            ),
        }
    }
}

impl std::error::Error for SyncError {}

/// The validated text and its accounted size after one synchronization step.
pub(crate) struct PreparedText {
    /// The text the VFS overlay will store, with a leading BOM stripped.
    pub(crate) text: Arc<str>,
    /// The byte length of `text`.
    pub(crate) bytes: usize,
}

impl PreparedText {
    /// Creates a prepared text from a shared value after validation.
    fn new(text: Arc<str>) -> Self {
        let bytes = text.len();
        Self { text, bytes }
    }
}

/// Returns `text` without a leading byte order mark.
pub(crate) fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Parses a document URI into its path.
pub(crate) fn path_of(uri: &str) -> Result<VfsPath, SyncError> {
    VfsPath::from_uri(uri).map_err(|_| SyncError::UnsupportedUri)
}

/// Validates a `textDocument/didOpen` notification.
pub(crate) fn prepare_open(
    table: &DocumentTable,
    path: &VfsPath,
    raw: &str,
    limits: &SyncLimits,
) -> Result<PreparedText, SyncError> {
    let text = strip_bom(raw);
    if text.len() > limits.max_document_bytes {
        return Err(SyncError::DocumentTooLarge);
    }
    if table.at_document_limit(path, limits) {
        return Err(SyncError::TooManyDocuments);
    }
    if table.exceeds_overlay_budget(path, text.len(), limits) {
        return Err(SyncError::OverlayBudgetExceeded);
    }
    Ok(PreparedText::new(Arc::from(text)))
}

/// Validates a `textDocument/didChange` notification.
///
/// The whole batch is validated and applied against an internal buffer before
/// the overlay changes. A full-text replacement is the only form accepted for
/// a desynchronized or rejected document.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_change(
    table: &DocumentTable,
    path: &VfsPath,
    entry: &DocumentEntry,
    current_text: Option<&Arc<str>>,
    params: &DidChangeTextDocumentParams,
    encoding: PositionEncoding,
    limits: &SyncLimits,
) -> Result<PreparedText, SyncError> {
    let version = params.text_document.version;
    if entry.version.is_some_and(|last| version <= last) {
        return Err(SyncError::StaleVersion);
    }
    let changes = &params.content_changes;
    if changes.len() > limits.max_changes_per_notification {
        return Err(SyncError::TooManyChanges);
    }
    let mut change_bytes = 0usize;
    for change in changes {
        change_bytes = change_bytes
            .checked_add(change.text.len())
            .and_then(|total| total.checked_add(limits.change_overhead_bytes))
            .filter(|total| *total <= limits.max_change_bytes_per_notification)
            .ok_or(SyncError::ChangeTooLarge)?;
    }
    let single_full = changes.len() == 1 && changes[0].range.is_none();
    match entry.state {
        DocumentState::Synced => {}
        DocumentState::Desynchronized => {
            if !single_full {
                return Err(SyncError::Desynchronized);
            }
        }
        DocumentState::RejectedTooLarge => {
            if !single_full {
                return Err(SyncError::RejectedTooLarge);
            }
        }
        DocumentState::Closed => return Err(SyncError::UnknownDocument),
    }
    if single_full {
        let text = strip_bom(&changes[0].text);
        if text.len() > limits.max_document_bytes {
            return Err(SyncError::DocumentTooLarge);
        }
        if table.exceeds_overlay_budget(path, text.len(), limits) {
            return Err(SyncError::OverlayBudgetExceeded);
        }
        return Ok(PreparedText::new(Arc::from(text)));
    }
    let current = current_text.ok_or(SyncError::UnknownDocument)?;
    let mut buffer = TextBuffer::new(current).map_err(|_| SyncError::DocumentTooLarge)?;
    let bom_headroom = '\u{feff}'.len_utf8();
    for change in changes {
        match &change.range {
            None => {
                if change.text.len() > limits.max_document_bytes.saturating_add(bom_headroom) {
                    return Err(SyncError::DocumentTooLarge);
                }
                buffer
                    .replace_all(&change.text)
                    .map_err(|_: LineIndexError| SyncError::DocumentTooLarge)?;
            }
            Some(range) => {
                if encoding == PositionEncoding::Utf8
                    && (!buffer.is_utf8_column_boundary(range.start.line, range.start.character)
                        || !buffer.is_utf8_column_boundary(range.end.line, range.end.character))
                {
                    // A UTF-8 column inside a multi-byte character cannot address
                    // a splice point; applying a clamped edit would corrupt the
                    // client and server text. Reject the batch and desynchronize.
                    return Err(SyncError::BadEdit);
                }
                let start = buffer.offset(range.start.line, range.start.character, encoding);
                let end = buffer.offset(range.end.line, range.end.character, encoding);
                let range = TextRange::new(start, end);
                let new_len = buffer
                    .len()
                    .saturating_sub(range.len() as usize)
                    .checked_add(change.text.len())
                    .ok_or(SyncError::DocumentTooLarge)?;
                if new_len > limits.max_document_bytes.saturating_add(bom_headroom) {
                    return Err(SyncError::DocumentTooLarge);
                }
                buffer
                    .splice(range, &change.text)
                    .map_err(|_| SyncError::BadEdit)?;
            }
        }
    }
    let stripped = strip_bom(buffer.text());
    if stripped.len() > limits.max_document_bytes {
        return Err(SyncError::DocumentTooLarge);
    }
    if table.exceeds_overlay_budget(path, stripped.len(), limits) {
        return Err(SyncError::OverlayBudgetExceeded);
    }
    if stripped.len() == buffer.len() {
        Ok(PreparedText::new(buffer.into_text()))
    } else {
        Ok(PreparedText::new(Arc::from(stripped)))
    }
}

/// Builds the batch for `textDocument/didOpen`.
///
/// When an older overlay of the path still exists at a version the client
/// cannot advance past, the batch closes it first so a fresh open establishes
/// a new baseline.
pub(crate) fn open_batch(
    path: &VfsPath,
    text: Arc<str>,
    version: i32,
    close_first: bool,
) -> ChangeBatch {
    let mut batch = ChangeBatch::new();
    if close_first {
        batch.push(Change::CloseOverlay { path: path.clone() });
    }
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text,
        version,
    });
    batch
}

/// Builds the batch for `textDocument/didChange`.
pub(crate) fn change_batch(path: &VfsPath, text: Arc<str>, version: i32) -> ChangeBatch {
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text,
        version,
    });
    batch
}

/// Builds the batch for `textDocument/didClose`.
pub(crate) fn close_batch(path: &VfsPath) -> ChangeBatch {
    let mut batch = ChangeBatch::new();
    batch.push(Change::CloseOverlay { path: path.clone() });
    batch
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{
        DidChangeTextDocumentParams, TextDocumentContentChangeEvent,
        VersionedTextDocumentIdentifier,
    };
    use seal_vfs::{FileId, PositionEncoding, VfsPath};

    use super::{SyncError, prepare_change, prepare_open};
    use crate::document_state::{DocumentState, DocumentTable};
    use crate::limits::SyncLimits;

    const URI: &str = "file:///ws/main.sl";

    fn path() -> VfsPath {
        super::path_of(URI).expect("the URI is valid")
    }

    fn edit(range: Option<lsp_types::Range>, text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range,
            range_length: None,
            text: text.to_owned(),
        }
    }

    fn range(start: (u32, u32), end: (u32, u32)) -> lsp_types::Range {
        lsp_types::Range {
            start: lsp_types::Position::new(start.0, start.1),
            end: lsp_types::Position::new(end.0, end.1),
        }
    }

    fn params(
        version: i32,
        changes: Vec<TextDocumentContentChangeEvent>,
    ) -> DidChangeTextDocumentParams {
        DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: URI.parse().expect("uri"),
                version,
            },
            content_changes: changes,
        }
    }

    fn open(
        table: &mut DocumentTable,
        limits: &SyncLimits,
        raw: &str,
    ) -> Result<crate::sync::PreparedText, SyncError> {
        prepare_open(table, &path(), raw, limits)
    }

    fn change(
        table: &DocumentTable,
        entry: &crate::document_state::DocumentEntry,
        current: Option<&Arc<str>>,
        params: &DidChangeTextDocumentParams,
        encoding: PositionEncoding,
        limits: &SyncLimits,
    ) -> Result<crate::sync::PreparedText, SyncError> {
        prepare_change(table, &path(), entry, current, params, encoding, limits)
    }

    #[test]
    fn opens_text_within_limits() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let prepared = open(&mut table, &limits, "\u{feff}func main() {}\n").expect("valid open");
        assert_eq!(&*prepared.text, "func main() {}\n");
        assert_eq!(prepared.bytes, 15);
        table.mark_synced(path(), 1, prepared.bytes, true);
        assert_eq!(table.state(&path()), DocumentState::Synced);
    }

    #[test]
    fn a_full_replacement_ignores_the_previous_text() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "abc").expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let prepared = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(2, vec![edit(None, "replaced")]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("valid edit");
        assert_eq!(&*prepared.text, "replaced");
    }

    #[test]
    fn applies_ranges_in_order_within_one_notification() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "abc").expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let prepared = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(
                2,
                vec![
                    edit(Some(range((0, 1), (0, 2))), "X"),
                    edit(Some(range((0, 2), (0, 3))), "Y"),
                ],
            ),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("valid edits");
        assert_eq!(&*prepared.text, "aXY");
    }

    #[test]
    fn respects_utf16_and_utf8_columns() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "a\u{1f600}b").expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let utf16 = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(2, vec![edit(Some(range((0, 1), (0, 3))), "")]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("valid edit");
        assert_eq!(&*utf16.text, "ab");
        let utf8 = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(3, vec![edit(Some(range((0, 1), (0, 5))), "")]),
            PositionEncoding::Utf8,
            &limits,
        )
        .expect("valid edit");
        assert_eq!(&*utf8.text, "ab");
        let utf32 = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(4, vec![edit(Some(range((0, 1), (0, 2))), "")]),
            PositionEncoding::Utf32,
            &limits,
        )
        .expect("valid edit");
        assert_eq!(&*utf32.text, "ab");
    }

    #[test]
    fn positions_past_the_end_are_clamped_instead_of_rejected() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "abc").expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let prepared = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(2, vec![edit(Some(range((9, 4), (9, 9))), "x")]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("positions are clamped");
        assert_eq!(&*prepared.text, "abcx");
    }

    #[test]
    fn a_split_character_desynchronizes_the_document() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "\u{e9}").expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let error = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(2, vec![edit(Some(range((0, 0), (0, 1))), "x")]),
            PositionEncoding::Utf8,
            &limits,
        )
        .err()
        .expect("a split character is rejected");
        assert_eq!(error, SyncError::BadEdit);
        assert_eq!(error.failure_state(), Some(DocumentState::Desynchronized));
    }

    #[test]
    fn every_split_character_offset_is_rejected_or_accepted_without_panicking() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let source = "a😀b\r\né";
        let opened = open(&mut table, &limits, source).expect("valid open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        for encoding in [
            PositionEncoding::Utf8,
            PositionEncoding::Utf16,
            PositionEncoding::Utf32,
        ] {
            for line in 0..2 {
                for column in 0..12 {
                    let changes = params(
                        2,
                        vec![edit(Some(range((line, column), (line, column))), "x")],
                    );
                    let result = change(
                        &table,
                        &entry,
                        Some(&opened.text),
                        &changes,
                        encoding,
                        &limits,
                    );
                    match result {
                        Ok(prepared) => assert!(prepared.text.contains('x')),
                        Err(SyncError::BadEdit) => {}
                        Err(error) => panic!("unexpected sync error: {error:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_for_an_unknown_document_is_rejected() {
        let table = DocumentTable::default();
        let entry = crate::document_state::DocumentEntry {
            state: DocumentState::Closed,
            generation: 0,
            version: None,
            bytes: 0,
            notified: false,
        };
        let error = change(
            &table,
            &entry,
            None,
            &params(1, vec![edit(None, "x")]),
            PositionEncoding::Utf16,
            &SyncLimits::default(),
        )
        .err()
        .expect("unknown document");
        assert_eq!(error, SyncError::UnknownDocument);
    }

    #[test]
    fn a_non_file_uri_is_rejected() {
        assert_eq!(
            super::path_of("untitled:Untitled-1"),
            Err(SyncError::UnsupportedUri)
        );
    }

    #[test]
    fn limits_are_checked_before_text_is_copied() {
        let limits = SyncLimits {
            max_document_bytes: 8,
            max_open_documents: 1,
            max_total_overlay_bytes: 12,
            max_changes_per_notification: 2,
            max_change_bytes_per_notification: 6,
            change_overhead_bytes: 0,
        };
        let mut table = DocumentTable::default();
        assert_eq!(
            open(&mut table, &limits, "123456789").err(),
            Some(SyncError::DocumentTooLarge)
        );
        let opened = open(&mut table, &limits, "12345678").expect("fitting open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let second = VfsPath::parse("/ws/second.sl").expect("path");
        assert_eq!(
            prepare_open(&table, &second, "12345678", &limits).err(),
            Some(SyncError::TooManyDocuments)
        );
        let mut budget_table = DocumentTable::default();
        let small = SyncLimits {
            max_open_documents: 4,
            ..limits
        };
        let first = open(&mut budget_table, &small, "123456").expect("open");
        budget_table.mark_synced(path(), 1, first.bytes, true);
        assert_eq!(
            prepare_open(&budget_table, &second, "12345678", &small).err(),
            Some(SyncError::OverlayBudgetExceeded)
        );
    }

    #[test]
    fn change_count_and_cumulative_bytes_are_bounded() {
        let limits = SyncLimits {
            max_changes_per_notification: 2,
            max_change_bytes_per_notification: 5,
            change_overhead_bytes: 1,
            ..SyncLimits::default()
        };
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "abc").expect("open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        assert_eq!(
            change(
                &table,
                &entry,
                Some(&opened.text),
                &params(2, vec![edit(None, "x"), edit(None, "x"), edit(None, "x")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::TooManyChanges)
        );
        assert_eq!(
            change(
                &table,
                &entry,
                Some(&opened.text),
                &params(3, vec![edit(None, "ab"), edit(None, "cd")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::ChangeTooLarge)
        );
    }

    #[test]
    fn stale_versions_are_rejected_and_desync_needs_a_full_replacement() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "abc").expect("open");
        table.mark_synced(path(), 2, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        assert_eq!(
            change(
                &table,
                &entry,
                Some(&opened.text),
                &params(2, vec![edit(None, "x")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::StaleVersion)
        );
        table.mark_failed(path(), DocumentState::Desynchronized, None);
        let entry = table.entry(&path()).expect("entry").clone();
        assert_eq!(
            change(
                &table,
                &entry,
                Some(&opened.text),
                &params(3, vec![edit(Some(range((0, 0), (0, 1))), "x")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::Desynchronized)
        );
        let recovered = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(3, vec![edit(None, "full")]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("a full replacement recovers");
        assert_eq!(&*recovered.text, "full");
    }

    #[test]
    fn rejected_documents_need_a_fitting_full_replacement() {
        let limits = SyncLimits {
            max_document_bytes: 4,
            ..SyncLimits::default()
        };
        let mut table = DocumentTable::default();
        table.mark_failed(path(), DocumentState::RejectedTooLarge, Some(1));
        let entry = table.entry(&path()).expect("entry").clone();
        assert_eq!(
            change(
                &table,
                &entry,
                None,
                &params(2, vec![edit(Some(range((0, 0), (0, 0))), "x")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::RejectedTooLarge)
        );
        assert_eq!(
            change(
                &table,
                &entry,
                None,
                &params(3, vec![edit(None, "too large")]),
                PositionEncoding::Utf16,
                &limits,
            )
            .err(),
            Some(SyncError::DocumentTooLarge)
        );
        let recovered = change(
            &table,
            &entry,
            None,
            &params(4, vec![edit(None, "four")]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("fitting replacement recovers");
        assert_eq!(&*recovered.text, "four");
    }

    #[test]
    fn incremental_and_full_sync_produce_the_same_text() {
        let limits = SyncLimits::default();
        let mut table = DocumentTable::default();
        let opened = open(&mut table, &limits, "func main() {\n  let x = 1;\n}\n").expect("open");
        table.mark_synced(path(), 1, opened.bytes, true);
        let entry = table.entry(&path()).expect("entry").clone();
        let incremental = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(
                2,
                vec![
                    edit(Some(range((1, 10), (1, 11))), "42"),
                    edit(Some(range((1, 2), (1, 7))), "count"),
                ],
            ),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("incremental edit");
        let expected = "func main() {\n  count = 42;\n}\n";
        assert_eq!(&*incremental.text, expected);
        let full = change(
            &table,
            &entry,
            Some(&opened.text),
            &params(2, vec![edit(None, expected)]),
            PositionEncoding::Utf16,
            &limits,
        )
        .expect("full replacement");
        assert_eq!(incremental.text, full.text);
    }

    #[test]
    fn closing_clears_the_table_and_bytes() {
        let mut table = DocumentTable::default();
        let limits = SyncLimits::default();
        let opened = open(&mut table, &limits, "abc").expect("open");
        table.mark_synced(path(), 1, opened.bytes, true);
        assert!(table.close(&path()).is_some());
        assert_eq!(table.state(&path()), DocumentState::Closed);
        assert_eq!(table.total_bytes(), 0);
    }

    #[test]
    fn the_file_id_type_is_available_for_cache_tests() {
        let _: Option<FileId> = None;
    }
}
