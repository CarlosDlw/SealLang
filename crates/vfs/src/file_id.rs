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

/// The first id reserved for files that the analysis generates.
///
/// A generated file — a macro expansion, for one — has text and spans like any
/// other document, but no path, no disk state, and no client document. Its id
/// comes from this range so it can never collide with a file the VFS allocated:
/// the VFS allocates densely from zero, and this base is far above any file
/// count a process reaches.
const SYNTHETIC_BASE: u32 = 0x4000_0000;

impl FileId {
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the id of the `index`th generated file.
    ///
    /// The caller assigns the index, so two revisions that generate the same
    /// files in the same order describe them with the same ids. The value is
    /// never registered in a [`Vfs`](crate::Vfs): it names a document the
    /// analysis owns, not a path the editor opened.
    pub const fn synthetic(index: u32) -> Self {
        Self(SYNTHETIC_BASE + index)
    }

    /// Returns whether this id belongs to a generated file.
    pub const fn is_synthetic(self) -> bool {
        self.0 >= SYNTHETIC_BASE
    }

    /// Returns the index [`FileId::synthetic`] was called with, for a generated
    /// file.
    pub const fn synthetic_index(self) -> Option<u32> {
        if self.is_synthetic() {
            Some(self.0 - SYNTHETIC_BASE)
        } else {
            None
        }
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
