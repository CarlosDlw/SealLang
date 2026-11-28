/// A half-open byte range inside one file.
///
/// The range is relative to the file's effective text after the byte order mark
/// was stripped, which is exactly the text the analysis sees. Offsets are byte
/// offsets, not characters; conversion to editor columns belongs to
/// [`LineIndex`](crate::LineIndex).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextRange {
    /// The inclusive start byte offset.
    pub start: u32,
    /// The exclusive end byte offset.
    pub end: u32,
}

impl TextRange {
    /// Creates a range, ordering the ends.
    #[inline]
    pub const fn new(start: u32, end: u32) -> Self {
        if start <= end {
            Self { start, end }
        } else {
            Self {
                start: end,
                end: start,
            }
        }
    }

    /// Returns an empty range at `offset`.
    #[inline]
    pub const fn empty(offset: u32) -> Self {
        Self {
            start: offset,
            end: offset,
        }
    }

    /// Returns the range length in bytes.
    #[inline]
    pub const fn len(self) -> u32 {
        self.end - self.start
    }

    /// Returns `true` when the range covers no bytes.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    /// Returns `true` when the range contains `offset`.
    #[inline]
    pub const fn contains(self, offset: u32) -> bool {
        self.start <= offset && offset < self.end
    }

    /// Clamps both ends into `0..=len`.
    #[inline]
    #[must_use]
    pub const fn clamp(self, len: u32) -> Self {
        let start = if self.start > len { len } else { self.start };
        let end = if self.end > len { len } else { self.end };
        Self { start, end }
    }
}
