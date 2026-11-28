use std::sync::Arc;

use crate::{FileId, FileState, Vfs, VfsPath};

/// One mutation of the virtual file system.
///
/// A batch is applied in order and atomically: every change becomes visible in
/// the new snapshot at once, and the analysis layer sees one revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Replace the disk-layer state of a file.
    SetFile {
        /// The file path.
        path: VfsPath,
        /// The new disk state.
        state: FileState,
    },
    /// Create or replace an editor overlay.
    ///
    /// The version must be greater than the current overlay version; an older
    /// or repeated version is ignored and reported in
    /// [`VfsChange::ignored`], because the text at the newer version is the
    /// text the user can see.
    SetOverlay {
        /// The document path.
        path: VfsPath,
        /// The full document text after the edit.
        text: Arc<str>,
        /// The client's document version.
        version: i32,
    },
    /// Drop an editor overlay and reveal the disk state again.
    CloseOverlay {
        /// The document path.
        path: VfsPath,
    },
}

/// An ordered set of changes applied as one snapshot.
#[derive(Clone, Debug, Default)]
pub struct ChangeBatch {
    changes: Vec<Change>,
}

impl ChangeBatch {
    /// Creates an empty batch.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a change.
    pub fn push(&mut self, change: Change) {
        self.changes.push(change);
    }

    /// Returns the changes in application order.
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// Returns `true` when the batch contains no changes.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Returns the number of changes.
    pub fn len(&self) -> usize {
        self.changes.len()
    }
}

/// One file whose effective text or disk state changed in a batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// The stable file identity.
    pub id: FileId,
    /// The file path.
    pub path: VfsPath,
    /// The effective text after the change, or `None` when the file has no
    /// analysis text (absent, unreadable, too large, or a closed overlay over
    /// an absent disk file).
    pub text: Option<Arc<str>>,
    /// Whether the effective text differs from the previous snapshot.
    pub text_changed: bool,
}

/// The result of applying a [`ChangeBatch`].
#[derive(Clone, Debug)]
pub struct VfsChange {
    /// The new snapshot.
    pub vfs: Arc<Vfs>,
    /// Each affected file once, in file-id order.
    pub changed: Vec<ChangedFile>,
    /// Files whose overlay update was rejected because its version was not
    /// greater than the version already stored.
    pub ignored: Vec<FileId>,
}

impl VfsChange {
    /// Returns `true` when no file was affected.
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }
}
