use std::fmt;

/// A stable identity for one file in the language server process.
///
/// The id is assigned the first time a path is mentioned and is never reused
/// for a different path. A file that is deleted keeps its id while the process
/// lives, so analysis caches and the symbol index can keep a stable key.
///
/// Ids are allocated by [`Vfs`](crate::Vfs); constructing one by hand is not
/// possible from outside the crate.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(u32);

impl FileId {
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the dense zero-based index of this file.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Returns the index as `usize`, for indexing vectors.
    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl fmt::Debug for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileId({})", self.0)
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
