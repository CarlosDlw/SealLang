//! Document synchronization: full open, incremental change, and close.
//!
//! The client's text is untrusted. A position is clamped by the line index, a
//! range that splits a character is rejected, and a change for a document the
//! server never opened is ignored. A malformed notification never corrupts the
//! stored text: the batch is built off to the side and only applied when every
//! change in it is valid.
//!
//! `didSave` carries text only as a hint. The overlay already holds the text the
//! editor shows, and a save does not change the document version, so the save
//! notification does not rewrite the overlay. Disk state is refreshed by the
//! loader in a later milestone.

use std::fmt;
use std::sync::Arc;

use lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
};
use seal_vfs::{Change, ChangeBatch, LineIndex, PositionEncoding, TextRange, Vfs, VfsPath, splice};

/// A document notification that cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncError {
    /// The URI is not a `file:` URI or cannot be parsed.
    UnsupportedUri,
    /// The document was never opened.
    UnknownDocument,
    /// A change range is outside the document or splits a character.
    BadEdit,
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedUri => f.write_str("document URI is not a supported file URI"),
            Self::UnknownDocument => f.write_str("document is not open"),
            Self::BadEdit => f.write_str("document change is not a valid edit"),
        }
    }
}

impl std::error::Error for SyncError {}

/// Builds the batch for `textDocument/didOpen`.
pub(crate) fn open_batch(
    params: &DidOpenTextDocumentParams,
) -> Result<(VfsPath, ChangeBatch), SyncError> {
    let path = path_of(params.text_document.uri.as_str())?;
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(params.text_document.text.as_str()),
        version: params.text_document.version,
    });
    Ok((path, batch))
}

/// Builds the batch for `textDocument/didChange`.
///
/// Every content change is applied in order against the text produced by the
/// previous one, which is what the protocol requires when a notification
/// carries more than one edit.
pub(crate) fn change_batch(
    vfs: &Vfs,
    params: &DidChangeTextDocumentParams,
    encoding: PositionEncoding,
) -> Result<ChangeBatch, SyncError> {
    let path = path_of(params.text_document.uri.as_str())?;
    let file = vfs.file_id(&path).ok_or(SyncError::UnknownDocument)?;
    let mut text = vfs.text(file).ok_or(SyncError::UnknownDocument)?.clone();
    for change in &params.content_changes {
        match &change.range {
            None => text = Arc::from(change.text.as_str()),
            Some(range) => {
                let index = LineIndex::new(Arc::clone(&text)).map_err(|_| SyncError::BadEdit)?;
                let start = index.offset(range.start.line, range.start.character, encoding);
                let end = index.offset(range.end.line, range.end.character, encoding);
                let edited = splice(&text, TextRange::new(start, end), &change.text)
                    .map_err(|_| SyncError::BadEdit)?;
                text = Arc::from(edited);
            }
        }
    }
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path,
        text,
        version: params.text_document.version,
    });
    Ok(batch)
}

/// Builds the batch for `textDocument/didClose`.
pub(crate) fn close_batch(
    params: &DidCloseTextDocumentParams,
) -> Result<(VfsPath, ChangeBatch), SyncError> {
    let path = path_of(params.text_document.uri.as_str())?;
    let mut batch = ChangeBatch::new();
    batch.push(Change::CloseOverlay { path: path.clone() });
    Ok((path, batch))
}

fn path_of(uri: &str) -> Result<VfsPath, SyncError> {
    VfsPath::from_uri(uri).map_err(|_| SyncError::UnsupportedUri)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{
        DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
        TextDocumentContentChangeEvent, TextDocumentItem, VersionedTextDocumentIdentifier,
    };
    use seal_vfs::{FileId, PositionEncoding, Vfs};

    use super::{SyncError, change_batch, open_batch};

    const URI: &str = "file:///ws/main.sl";

    fn opened(text: &str) -> (Arc<Vfs>, FileId) {
        let params = DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: URI.parse().expect("uri"),
                language_id: "seal".to_owned(),
                version: 1,
                text: text.to_owned(),
            },
        };
        let (path, batch) = open_batch(&params).expect("batch");
        let change = Vfs::new().apply(&batch);
        let id = change.vfs.file_id(&path).expect("registered");
        (change.vfs, id)
    }

    fn edit(range: Option<lsp_types::Range>, text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range,
            range_length: None,
            text: text.to_owned(),
        }
    }

    fn change(
        vfs: &Vfs,
        version: i32,
        changes: Vec<TextDocumentContentChangeEvent>,
    ) -> Result<seal_vfs::VfsChange, SyncError> {
        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: URI.parse().expect("uri"),
                version,
            },
            content_changes: changes,
        };
        let batch = change_batch(vfs, &params, PositionEncoding::Utf16)?;
        Ok(vfs.apply(&batch))
    }

    fn range(start: (u32, u32), end: (u32, u32)) -> lsp_types::Range {
        lsp_types::Range {
            start: lsp_types::Position::new(start.0, start.1),
            end: lsp_types::Position::new(end.0, end.1),
        }
    }

    #[test]
    fn opens_text_as_an_overlay() {
        let (vfs, file) = opened("func main() {}\n");
        assert_eq!(&**vfs.text(file).expect("text"), "func main() {}\n");
        assert_eq!(vfs.overlay_version(file), Some(1));
    }

    #[test]
    fn applies_ranges_in_order_within_one_notification() {
        let (vfs, file) = opened("abc");
        let change = change(
            &vfs,
            2,
            vec![
                edit(Some(range((0, 1), (0, 2))), "X"),
                edit(Some(range((0, 2), (0, 3))), "Y"),
            ],
        )
        .expect("valid edits");
        assert_eq!(&**change.vfs.text(file).expect("text"), "aXY");
    }

    #[test]
    fn respects_utf16_columns() {
        let (vfs, file) = opened("a\u{1f600}b");
        let change =
            change(&vfs, 2, vec![edit(Some(range((0, 1), (0, 3))), "")]).expect("valid edit");
        assert_eq!(&**change.vfs.text(file).expect("text"), "ab");
    }

    #[test]
    fn a_full_replacement_ignores_the_previous_text() {
        let (vfs, file) = opened("abc");
        let change = change(&vfs, 2, vec![edit(None, "replaced")]).expect("valid edit");
        assert_eq!(&**change.vfs.text(file).expect("text"), "replaced");
    }

    #[test]
    fn positions_past_the_end_are_clamped_instead_of_rejected() {
        let (vfs, file) = opened("abc");
        let change = change(&vfs, 2, vec![edit(Some(range((9, 4), (9, 9))), "x")])
            .expect("positions are clamped");
        assert_eq!(&**change.vfs.text(file).expect("text"), "abcx");
    }

    #[test]
    fn a_change_for_an_unknown_document_is_rejected() {
        let vfs = Vfs::new();
        assert!(matches!(
            change(&vfs, 1, vec![edit(None, "x")]),
            Err(SyncError::UnknownDocument)
        ));
    }

    #[test]
    fn a_non_file_uri_is_rejected() {
        let params = DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: "untitled:Untitled-1".parse().expect("uri"),
                language_id: "seal".to_owned(),
                version: 1,
                text: String::new(),
            },
        };
        assert!(matches!(
            open_batch(&params),
            Err(SyncError::UnsupportedUri)
        ));
    }

    #[test]
    fn closing_reveals_no_text_when_there_is_no_disk_state() {
        let params = DidCloseTextDocumentParams {
            text_document: lsp_types::TextDocumentIdentifier {
                uri: URI.parse().expect("uri"),
            },
        };
        let (vfs, file) = opened("abc");
        let (_, batch) = super::close_batch(&params).expect("batch");
        let change = vfs.apply(&batch);
        assert!(change.vfs.text(file).is_none());
        assert!(!change.vfs.is_open(file));
    }
}
