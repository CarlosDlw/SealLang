//! Compact source spans.
//!
//! A [`Span`] is a half-open byte range inside exactly one source file. The
//! [`FileId`] travels with the range, so a span can never cross a file
//! boundary and positions stay comparable across revisions: the same text in
//! the same file always produces the same bytes, independent of which other
//! files a session has registered.
//!
//! Spans are 12 bytes. Keeping the file id inline costs four bytes and removes
//! the global position space, its generation-dependent offsets, and the
//! inter-file gap that old spans had to avoid.

use std::fmt;

use seal_index::{Idx, newtype_index};

newtype_index! {
    /// Identifies a file registered in a [`crate::SourceMap`].
    pub struct FileId;
}

/// A byte position inside one source file.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BytePos(u32);

impl BytePos {
    /// Creates a position from a raw file-local offset.
    #[inline]
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }

    /// Returns the raw file-local offset.
    #[inline]
    pub const fn to_u32(self) -> u32 {
        self.0
    }

    /// Returns the raw file-local offset as `usize`.
    #[inline]
    pub const fn to_usize(self) -> usize {
        self.0 as usize
    }
}

impl fmt::Debug for BytePos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BytePos({})", self.0)
    }
}

/// A half-open byte range inside one source file.
///
/// Fields are private because only a source map can validate a span. Two spans
/// are ordered by file, then by start, which keeps diagnostic ordering
/// deterministic and matches registration order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    file: FileId,
    lo: BytePos,
    hi: BytePos,
}

impl Default for Span {
    fn default() -> Self {
        Self {
            file: FileId::from_usize(0),
            lo: BytePos(0),
            hi: BytePos(0),
        }
    }
}

impl Span {
    /// Creates a span. Crate-internal: `SourceMap` validates bounds and UTF-8
    /// boundaries before calling this.
    #[inline]
    pub(crate) const fn new(file: FileId, lo: BytePos, hi: BytePos) -> Self {
        Self { file, lo, hi }
    }

    /// Returns the file this span belongs to.
    #[inline]
    pub const fn file(self) -> FileId {
        self.file
    }

    /// Returns the start position.
    #[inline]
    pub const fn lo(self) -> BytePos {
        self.lo
    }

    /// Returns the exclusive end position.
    #[inline]
    pub const fn hi(self) -> BytePos {
        self.hi
    }

    /// Returns the length in bytes.
    #[inline]
    pub const fn len(self) -> u32 {
        self.hi.0 - self.lo.0
    }

    /// Returns `true` if the span covers no bytes.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.lo.0 == self.hi.0
    }

    /// Returns `true` if `position` lies inside the span.
    #[inline]
    pub const fn contains(self, position: BytePos) -> bool {
        self.lo.0 <= position.0 && position.0 < self.hi.0
    }

    /// Returns `true` if `other` is fully contained in this span.
    ///
    /// A span in another file is never contained.
    #[inline]
    pub fn contains_span(self, other: Span) -> bool {
        self.file == other.file && self.lo.0 <= other.lo.0 && other.hi.0 <= self.hi.0
    }

    /// Splits the span at `offset` bytes from its start.
    ///
    /// The two returned spans are adjacent and cover exactly this span. The
    /// lexer emits multi-character tokens such as `>>`; the parser uses this to
    /// recover the two `>` tokens required by nested generic argument lists.
    ///
    /// # Panics
    ///
    /// Panics if `offset` is greater than the span's length.
    #[inline]
    pub fn split(self, offset: u32) -> (Span, Span) {
        assert!(offset <= self.len(), "split offset is outside the span");
        let middle = BytePos::from_u32(self.lo.0 + offset);
        (
            Span::new(self.file, self.lo, middle),
            Span::new(self.file, middle, self.hi),
        )
    }

    /// Returns the smallest span covering both spans.
    ///
    /// Parsers extend a node's span from its first token to its last. Tokens of
    /// one parse always come from one file, so combining spans from different
    /// files is a caller bug; the receiver is returned unchanged in that case
    /// instead of producing a span that claims bytes of another file.
    #[inline]
    pub fn cover(self, other: Span) -> Span {
        if self.file != other.file {
            return self;
        }
        Span::new(self.file, self.lo.min(other.lo), self.hi.max(other.hi))
    }
}

impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The file is available through `file()`. Leaving it out keeps debug
        // renderings stable for fingerprinting a body across source revisions.
        write!(f, "{}..{}", self.lo.0, self.hi.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{BytePos, FileId, Span};
    use seal_index::Idx;

    fn at(lo: u32, hi: u32) -> Span {
        Span::new(
            FileId::from_usize(0),
            BytePos::from_u32(lo),
            BytePos::from_u32(hi),
        )
    }

    #[test]
    fn span_predicates() {
        let span = at(10, 20);
        assert_eq!(span.len(), 10);
        assert!(!span.is_empty());
        assert!(span.contains(BytePos::from_u32(10)));
        assert!(span.contains(BytePos::from_u32(19)));
        assert!(!span.contains(BytePos::from_u32(20)));
        assert!(span.contains_span(at(12, 15)));
        assert!(!span.contains_span(at(12, 21)));
    }

    #[test]
    fn empty_span_contains_nothing() {
        let span = at(5, 5);
        assert!(span.is_empty());
        assert_eq!(span.len(), 0);
        assert!(!span.contains(BytePos::from_u32(5)));
    }

    #[test]
    fn covering_spans_extends_to_both_ends() {
        let first = at(10, 12);
        let second = at(12, 20);
        assert_eq!(first.cover(second), at(10, 20));
        assert_eq!(second.cover(first), first.cover(second));
        assert_eq!(first.cover(first), first);

        let empty = at(15, 15);
        assert_eq!(first.cover(empty), at(10, 15));
    }

    #[test]
    fn covering_keeps_the_receiver_when_files_differ() {
        let first = at(10, 12);
        let other = Span::new(
            FileId::from_usize(1),
            BytePos::from_u32(0),
            BytePos::from_u32(4),
        );
        assert_eq!(first.cover(other), first);
    }

    #[test]
    fn splitting_produces_adjacent_spans() {
        let span = at(10, 12);
        let (first, second) = span.split(1);
        assert_eq!(first, at(10, 11));
        assert_eq!(second, at(11, 12));
        assert_eq!(first.cover(second), span);
    }

    #[test]
    fn span_is_twelve_bytes() {
        assert_eq!(std::mem::size_of::<Span>(), 12);
    }
}
