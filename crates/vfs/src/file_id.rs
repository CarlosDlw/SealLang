use std::fmt;

/// A stable identity for one file in the language server process.
///
/// The id is assigned the first time a path is mentioned and is never reused
/// for a different path. A file that is deleted keeps its id while the process
/// lives, so analysis caches and the symbol index can keep a stable key.
///
/// Ids are allocated by [`Vfs`](crate::Vfs); constructing one by hand is not
/// possible from outside the crate.
///
/// Real files use a dense index below [`SYNTHETIC_BASE`]. Generated files use a
/// wider identity: a scope plus an ordinal inside that scope. Two cached
/// lowerings, or a header and a body pass, can therefore both own generated
/// documents without ever colliding. The legacy [`FileId::synthetic`]
/// constructor keeps the original single-scope range so existing values and
/// tests stay valid.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(u128);

/// The first id reserved for files that the analysis generates.
///
/// A generated file — a macro expansion, for one — has text and spans like any
/// other document, but no path, no disk state, and no client document. Its id
/// comes from this range so it can never collide with a file the VFS allocated:
/// the VFS allocates densely from zero, and this base is far above any file
/// count a process reaches.
const SYNTHETIC_BASE: u128 = 0x4000_0000;

impl FileId {
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw as u128)
    }

    /// Returns the id of the `index`th generated file.
    ///
    /// The caller assigns the index, so two revisions that generate the same
    /// files in the same order describe them with the same ids. The value is
    /// never registered in a [`Vfs`](crate::Vfs): it names a document the
    /// analysis owns, not a path the editor opened.
    pub const fn synthetic(index: u32) -> Self {
        Self(SYNTHETIC_BASE + index as u128)
    }

    /// Returns the id of the `index`th generated file in a named scope.
    ///
    /// Scope `0` with a small index equals [`FileId::synthetic`]. Any other
    /// scope occupies its own disjoint range, so generated documents from
    /// different packages, owners, or lowering phases can be cached side by
    /// side without a shared allocator.
    pub const fn scoped_synthetic(scope: u64, index: u32) -> Self {
        Self(SYNTHETIC_BASE | ((scope as u128) << 32) | index as u128)
    }

    /// Returns whether this id belongs to a generated file.
    pub const fn is_synthetic(self) -> bool {
        self.0 >= SYNTHETIC_BASE
    }

    /// Returns the index [`FileId::synthetic`] was called with, for a legacy
    /// generated file.
    pub const fn synthetic_index(self) -> Option<u32> {
        if self.is_synthetic() {
            let index = self.0 - SYNTHETIC_BASE;
            if index <= u32::MAX as u128 {
                return Some(index as u32);
            }
        }
        None
    }

    /// Returns the scope of a generated file, or `None` for a real file.
    ///
    /// Legacy ids from [`FileId::synthetic`] report scope zero. Scoped ids
    /// report the scope passed to [`FileId::scoped_synthetic`].
    pub const fn synthetic_scope(self) -> Option<u64> {
        if !self.is_synthetic() {
            return None;
        }
        let offset = self.0 - SYNTHETIC_BASE;
        if offset <= u32::MAX as u128 {
            Some(0)
        } else {
            Some((offset >> 32) as u64)
        }
    }

    /// Returns the local index of a generated file inside its scope.
    pub const fn synthetic_local_index(self) -> Option<u32> {
        if !self.is_synthetic() {
            return None;
        }
        Some((self.0 - SYNTHETIC_BASE) as u32)
    }

    /// Returns the dense zero-based index of a real file, or the low 32 bits of
    /// a legacy synthetic id.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0 as u32
    }

    /// Returns the full 128-bit identity.
    #[inline]
    pub const fn as_u128(self) -> u128 {
        self.0
    }

    /// Returns the index as `usize`, for indexing vectors.
    ///
    /// Real files are dense and below `SYNTHETIC_BASE`; generated files are
    /// never indexed in a VFS table and use [`FileId::as_u128`] when a stable
    /// key is needed.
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
