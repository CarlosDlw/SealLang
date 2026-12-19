//! Registered source files.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use seal_hash::{Fingerprint, stable_hash_of};

use crate::error::{SourceMapError, SpanError};
use crate::file_name::FileName;
use crate::line_index::{LineCol, LineIndex};
use crate::source_map::MAX_FILE_SIZE;
use crate::span::{BytePos, FileId, Span};

/// A source file registered in a [`crate::SourceMap`].
///
/// The text is stored after BOM removal, so all byte offsets are relative to the
/// file as the compiler sees it, not to the bytes on disk.
pub struct SourceFile {
    id: FileId,
    name: FileName,
    text: Arc<str>,
    has_bom: bool,
    content_hash: Fingerprint,
    lines: OnceLock<LineIndex>,
}

impl SourceFile {
    pub(crate) fn new(
        name: FileName,
        text: impl Into<Arc<str>>,
        id: FileId,
        has_bom: bool,
    ) -> Self {
        let text: Arc<str> = text.into();
        let content_hash = stable_hash_of(&text);
        Self {
            id,
            name,
            text,
            has_bom,
            content_hash,
            lines: OnceLock::new(),
        }
    }

    /// Creates a source file registered under an explicit id.
    ///
    /// A [`crate::SourceMap`] assigns ids in registration order. A long-lived
    /// embedder (the language server) assigns its own ids and needs the spans it
    /// produces to carry them, so this constructor takes the id from the
    /// caller. The result is not registered anywhere: the caller is responsible
    /// for keeping the id unique in whatever map or database the file belongs
    /// to.
    ///
    /// The BOM and size rules are the ones [`crate::SourceMap::add_file`]
    /// applies, so a file read through either path has identical offsets.
    pub fn with_id(
        name: FileName,
        text: impl Into<Arc<str>>,
        id: FileId,
    ) -> Result<Self, SourceMapError> {
        Self::with_shared_id(name, text.into(), id)
    }

    /// Creates a source file over already shared text under an explicit id.
    ///
    /// Without a leading BOM the stored text shares the caller's allocation, so
    /// a caller that holds the text as an [`Arc<str>`] pays no copy. The BOM and
    /// size rules are identical to [`SourceFile::with_id`].
    pub fn with_shared_id(
        name: FileName,
        text: Arc<str>,
        id: FileId,
    ) -> Result<Self, SourceMapError> {
        let (text, has_bom) = split_bom_shared(text);
        let len = u32::try_from(text.len()).map_err(|_| SourceMapError::FileTooLarge {
            len: text.len() as u64,
            max: MAX_FILE_SIZE,
        })?;
        if len > MAX_FILE_SIZE {
            return Err(SourceMapError::FileTooLarge {
                len: text.len() as u64,
                max: MAX_FILE_SIZE,
            });
        }
        if id.index() >= FileId::MAX.index() {
            return Err(SourceMapError::InvalidFileId { id: id.index() });
        }
        Ok(Self::new(name, text, id, has_bom))
    }

    /// Returns the id this file is registered under.
    #[inline]
    pub fn id(&self) -> FileId {
        self.id
    }

    /// Returns the file name.
    #[inline]
    pub fn name(&self) -> &FileName {
        &self.name
    }

    /// Returns the file text, without a leading BOM.
    #[inline]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the shared file text, without a leading BOM.
    ///
    /// The returned handle shares the stored allocation; consumers that keep
    /// the text can clone it without copying the bytes.
    #[inline]
    pub fn shared_text(&self) -> &Arc<str> {
        &self.text
    }

    /// Returns the file length in bytes.
    #[inline]
    pub fn len(&self) -> u32 {
        self.text.len() as u32
    }

    /// Returns `true` for an empty file.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns `true` if the file on disk started with a UTF-8 BOM, which was
    /// removed from the stored text.
    #[inline]
    pub fn has_bom(&self) -> bool {
        self.has_bom
    }

    /// Returns a stable hash of the file contents.
    #[inline]
    pub fn content_hash(&self) -> Fingerprint {
        self.content_hash
    }

    /// Returns the lazily built line index.
    pub fn lines(&self) -> &LineIndex {
        self.lines.get_or_init(|| LineIndex::new(&self.text))
    }

    /// Returns `true` if the file-local position is inside this file.
    ///
    /// The end position belongs to the file, so an empty span at end of file is
    /// still addressable.
    #[inline]
    pub fn contains(&self, position: BytePos) -> bool {
        position.to_u32() <= self.len()
    }

    /// Returns `true` if the span belongs to this file and lies inside it.
    #[inline]
    pub fn contains_span(&self, span: Span) -> bool {
        span.file() == self.id
            && span.lo().to_u32() <= span.hi().to_u32()
            && span.hi().to_u32() <= self.len()
    }

    /// Creates a span from a file-local byte range.
    pub fn span(&self, range: Range<u32>) -> Result<Span, SpanError> {
        self.validate_local_range(&range)?;
        Ok(Span::new(
            self.id,
            BytePos::from_u32(range.start),
            BytePos::from_u32(range.end),
        ))
    }

    /// Returns the span covering the whole file.
    #[inline]
    pub fn full_span(&self) -> Span {
        Span::new(self.id, BytePos::from_u32(0), BytePos::from_u32(self.len()))
    }

    /// Returns the empty span at the file start.
    #[inline]
    pub fn empty_span(&self) -> Span {
        Span::new(self.id, BytePos::from_u32(0), BytePos::from_u32(0))
    }

    /// Returns the text covered by a span of this file.
    pub fn snippet(&self, span: Span) -> Result<&str, SpanError> {
        if span.file() != self.id {
            return Err(SpanError::ForeignFile);
        }
        let (lo, hi) = (span.lo().to_u32(), span.hi().to_u32());
        self.validate_local_range(&(lo..hi))?;
        Ok(&self.text[lo as usize..hi as usize])
    }

    /// Returns the one-based position of a file-local position.
    pub fn line_col(&self, position: BytePos) -> Result<LineCol, SpanError> {
        if !self.contains(position) {
            return Err(SpanError::OutOfBounds {
                end: position.to_u32(),
                len: self.len(),
            });
        }
        self.lines().line_col(&self.text, position.to_u32())
    }

    /// Returns the text of a zero-based line, without its line ending.
    pub fn line_text(&self, line: u32) -> Option<&str> {
        self.lines().line_text(&self.text, line)
    }

    /// Returns the byte range of a zero-based line, without its line ending.
    pub fn line_range(&self, line: u32) -> Option<Range<u32>> {
        self.lines().line_range(&self.text, line)
    }

    /// Returns the zero-based line containing a file-local position.
    pub fn line_of(&self, position: BytePos) -> Option<u32> {
        if !self.contains(position) {
            return None;
        }
        Some(self.lines().line_of(position.to_u32()))
    }

    fn validate_local_range(&self, range: &Range<u32>) -> Result<(), SpanError> {
        if range.start > range.end {
            return Err(SpanError::InvalidRange {
                start: range.start,
                end: range.end,
            });
        }
        if range.end > self.len() {
            return Err(SpanError::OutOfBounds {
                end: range.end,
                len: self.len(),
            });
        }
        if !self.text.is_char_boundary(range.start as usize) {
            return Err(SpanError::NotCharBoundary {
                offset: range.start,
            });
        }
        if !self.text.is_char_boundary(range.end as usize) {
            return Err(SpanError::NotCharBoundary { offset: range.end });
        }
        Ok(())
    }
}

/// Removes a leading BOM without copying text when none is present.
///
/// Offsets are relative to the stored text, so every path that stores source
/// text must strip the BOM exactly once. The source map and
/// [`SourceFile::with_id`] share this function for that reason.
pub(crate) fn split_bom_shared(text: Arc<str>) -> (Arc<str>, bool) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (Arc::from(rest), true),
        None => (text, false),
    }
}

impl std::fmt::Debug for SourceFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceFile")
            .field("name", &self.name)
            .field("id", &self.id)
            .field("len", &self.len())
            .field("has_bom", &self.has_bom)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SourceFile;
    use crate::error::SpanError;
    use crate::file_name::FileName;
    use crate::span::{BytePos, FileId, Span};
    use seal_index::Idx;

    fn file(text: &str) -> SourceFile {
        SourceFile::new(
            FileName::virtual_name("test"),
            text.to_owned(),
            FileId::from_usize(0),
            false,
        )
    }

    #[test]
    fn shared_text_is_kept_without_copying() {
        let text: Arc<str> = Arc::from("shared source text");
        let file = SourceFile::with_shared_id(
            FileName::virtual_name("shared"),
            Arc::clone(&text),
            FileId::from_usize(3),
        )
        .expect("the file is valid");
        assert!(Arc::ptr_eq(file.shared_text(), &text));
        assert_eq!(file.text(), "shared source text");
        assert_eq!(file.len(), text.len() as u32);
        assert_eq!(file.span(0..6).expect("valid range").file().index(), 3);

        let bom: Arc<str> = Arc::from("\u{feff}hi");
        let stripped =
            SourceFile::with_shared_id(FileName::virtual_name("bom"), bom, FileId::from_usize(4))
                .expect("the file is valid");
        assert_eq!(stripped.text(), "hi");
        assert!(stripped.has_bom());
        assert_eq!(stripped.len(), 2);
    }

    #[test]
    fn an_explicit_id_travels_with_every_span() {
        let file = SourceFile::with_id(
            FileName::virtual_name("test"),
            "hello".to_owned(),
            FileId::from_usize(7),
        )
        .expect("file is valid");
        assert_eq!(file.id(), FileId::from_usize(7));
        let span = file.span(1..3).expect("valid range");
        assert_eq!(span.file(), FileId::from_usize(7));
        assert_eq!(span.lo(), BytePos::from_u32(1));
        assert_eq!(span.hi(), BytePos::from_u32(3));
        assert_eq!(file.snippet(span), Ok("el"));
    }

    #[test]
    fn an_explicit_id_strips_the_bom() {
        let file = SourceFile::with_id(
            FileName::virtual_name("test"),
            "\u{feff}hello".to_owned(),
            FileId::from_usize(2),
        )
        .expect("file is valid");
        assert_eq!(file.text(), "hello");
        assert!(file.has_bom());
        assert_eq!(file.len(), 5);
        assert_eq!(
            file.span(0..1).expect("valid range").lo(),
            BytePos::from_u32(0)
        );
    }

    #[test]
    fn the_reserved_file_id_is_rejected() {
        let error = SourceFile::with_id(
            FileName::virtual_name("test"),
            "hello".to_owned(),
            FileId::MAX,
        )
        .expect_err("the maximum id is reserved");
        assert_eq!(
            error,
            crate::error::SourceMapError::InvalidFileId {
                id: FileId::MAX.index()
            }
        );
    }

    #[test]
    fn spans_are_file_local() {
        let file = file("hello");
        assert_eq!(file.len(), 5);
        assert_eq!(file.id(), FileId::from_usize(0));
        let span = file.span(1..3).expect("valid range");
        assert_eq!(span.file(), FileId::from_usize(0));
        assert_eq!(span.lo(), BytePos::from_u32(1));
        assert_eq!(span.hi(), BytePos::from_u32(3));
        assert_eq!(file.snippet(span), Ok("el"));
        assert!(file.contains(BytePos::from_u32(5)));
        assert!(!file.contains(BytePos::from_u32(6)));
    }

    #[test]
    fn invalid_ranges_are_rejected() {
        let file = file("é");
        assert_eq!(
            file.span(1..2),
            Err(SpanError::NotCharBoundary { offset: 1 })
        );
        assert_eq!(
            file.span(0..3),
            Err(SpanError::OutOfBounds { end: 3, len: 2 })
        );
        let (start, end) = (2, 1);
        assert_eq!(
            file.span(start..end),
            Err(SpanError::InvalidRange { start: 2, end: 1 })
        );
    }

    #[test]
    fn snippet_from_another_file_is_rejected() {
        let file = file("abc");
        let map = crate::SourceMap::new();
        map.add_file(FileName::virtual_name("first"), "xyz".to_owned())
            .expect("first file registers");
        let foreign = map
            .add_file_distinct(FileName::virtual_name("other"), "uvw".to_owned())
            .expect("second file registers");
        assert_ne!(foreign, file.id());
        let span = Span::new(foreign, BytePos::from_u32(0), BytePos::from_u32(1));
        assert_eq!(file.snippet(span), Err(SpanError::ForeignFile));
    }

    #[test]
    fn content_hash_changes_with_content() {
        let a = file("abc");
        let b = file("abd");
        assert_ne!(a.content_hash(), b.content_hash());
        assert_eq!(a.content_hash(), file("abc").content_hash());
    }

    #[test]
    fn line_helpers_use_local_offsets() {
        let file = file("a\nbc");
        assert_eq!(file.line_text(0), Some("a"));
        assert_eq!(file.line_text(1), Some("bc"));
        assert_eq!(file.line_of(BytePos::from_u32(2)), Some(1));
        assert_eq!(file.line_of(BytePos::from_u32(5)), None);
        assert_eq!(file.line_range(1), Some(2..4));
    }
}
