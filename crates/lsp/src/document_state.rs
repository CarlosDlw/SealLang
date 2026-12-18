//! Per-document synchronization state and overlay byte accounting.
//!
//! The table is owned by the server loop. It records the state a document
//! reached under the synchronization contract and the generation that
//! identifies its current state. A failed document never leaves the analysis
//! silently answering from text the editor no longer shows.

use std::collections::HashMap;

use seal_vfs::VfsPath;

use crate::limits::SyncLimits;

/// The synchronization state of one document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DocumentState {
    /// The document is not open in this server.
    #[default]
    Closed,
    /// The overlay matches the editor text and analysis may answer for it.
    Synced,
    /// The baseline was lost or a change was invalid. Only a full-text
    /// replacement, a fresh open, or a close recovers the document.
    Desynchronized,
    /// The document exceeded a size or count limit. Only a fitting full-text
    /// replacement, a fresh open, or a close recovers the document.
    RejectedTooLarge,
}

/// The tracked state of one open document.
#[derive(Clone, Debug)]
pub(crate) struct DocumentEntry {
    /// The current synchronization state.
    pub(crate) state: DocumentState,
    /// The generation of this state, used in document stamps.
    pub(crate) generation: u64,
    /// The last accepted or rejected client version.
    pub(crate) version: Option<i32>,
    /// The overlay bytes this document accounts for.
    pub(crate) bytes: usize,
    /// Whether the current failure state already warned the user.
    pub(crate) notified: bool,
}

/// The synchronization table of every document the client opened.
#[derive(Default)]
pub(crate) struct DocumentTable {
    entries: HashMap<VfsPath, DocumentEntry>,
    total_bytes: usize,
    next_generation: u64,
}

/// The outcome of moving one document to a failure state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FailedTransition {
    /// Whether the user warning should be sent for this transition.
    pub(crate) notify: bool,
    /// Whether the document had an admitted overlay before the failure.
    pub(crate) had_overlay: bool,
}

impl DocumentTable {
    /// Returns the entry of a path, when the document is tracked.
    pub(crate) fn entry(&self, path: &VfsPath) -> Option<&DocumentEntry> {
        self.entries.get(path)
    }

    /// Returns the state of a path.
    pub(crate) fn state(&self, path: &VfsPath) -> DocumentState {
        self.entries
            .get(path)
            .map_or(DocumentState::Closed, |entry| entry.state)
    }

    /// Returns the current state generation of a path.
    pub(crate) fn generation(&self, path: &VfsPath) -> u64 {
        self.entries.get(path).map_or(0, |entry| entry.generation)
    }

    /// Returns the overlay bytes one path accounts for.
    pub(crate) fn bytes_of(&self, path: &VfsPath) -> usize {
        self.entries.get(path).map_or(0, |entry| entry.bytes)
    }

    /// Returns the total bytes all open overlays account for.
    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Returns the number of tracked open documents.
    pub(crate) fn active_count(&self) -> usize {
        self.entries.len()
    }

    /// Returns how many documents are in one state.
    pub(crate) fn count(&self, state: DocumentState) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.state == state)
            .count()
    }

    /// Returns whether opening a new path would exceed the open-document cap.
    pub(crate) fn at_document_limit(&self, path: &VfsPath, limits: &SyncLimits) -> bool {
        !self.entries.contains_key(path) && self.entries.len() >= limits.max_open_documents
    }

    /// Returns whether replacing the bytes of `path` would exceed the overlay
    /// byte budget.
    pub(crate) fn exceeds_overlay_budget(
        &self,
        path: &VfsPath,
        new_bytes: usize,
        limits: &SyncLimits,
    ) -> bool {
        let old_bytes = self.bytes_of(path);
        self.total_bytes
            .saturating_sub(old_bytes)
            .checked_add(new_bytes)
            .is_none_or(|total| total > limits.max_total_overlay_bytes)
    }

    /// Marks a document synced with its accepted text size.
    ///
    /// When `new_generation` is true the open lifecycle or a recovery begins
    /// and the generation advances; a normal edit keeps the open generation.
    pub(crate) fn mark_synced(
        &mut self,
        path: VfsPath,
        version: i32,
        bytes: usize,
        new_generation: bool,
    ) -> u64 {
        let previous = self.entries.remove(&path);
        let old_bytes = previous.as_ref().map_or(0, |entry| entry.bytes);
        self.total_bytes = self.total_bytes.saturating_sub(old_bytes) + bytes;
        let generation = if new_generation {
            self.next_generation = self.next_generation.wrapping_add(1);
            self.next_generation
        } else {
            previous.as_ref().map_or_else(
                || {
                    self.next_generation = self.next_generation.wrapping_add(1);
                    self.next_generation
                },
                |entry| entry.generation,
            )
        };
        let notified = previous
            .as_ref()
            .is_some_and(|entry| entry.state == DocumentState::Synced && entry.notified);
        self.entries.insert(
            path,
            DocumentEntry {
                state: DocumentState::Synced,
                generation,
                version: Some(version),
                bytes,
                notified,
            },
        );
        generation
    }

    /// Marks a document failed in `state` and releases its accounted bytes.
    ///
    /// `version` is recorded when the failure came from a notification that
    /// carries a version; a rejected change keeps the last applied version.
    pub(crate) fn mark_failed(
        &mut self,
        path: VfsPath,
        state: DocumentState,
        version: Option<i32>,
    ) -> FailedTransition {
        let previous = self.entries.remove(&path);
        let old_bytes = previous.as_ref().map_or(0, |entry| entry.bytes);
        self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        self.next_generation = self.next_generation.wrapping_add(1);
        let already_warned = previous
            .as_ref()
            .is_some_and(|entry| entry.state == state && entry.notified);
        let last_version = version.or_else(|| previous.as_ref().and_then(|entry| entry.version));
        let had_overlay = previous.as_ref().is_some_and(|entry| entry.bytes > 0);
        let notify = !already_warned;
        self.entries.insert(
            path,
            DocumentEntry {
                state,
                generation: self.next_generation,
                version: last_version,
                bytes: 0,
                notified: true,
            },
        );
        FailedTransition {
            notify,
            had_overlay,
        }
    }

    /// Closes a document and releases its tracked state and bytes.
    pub(crate) fn close(&mut self, path: &VfsPath) -> Option<DocumentEntry> {
        let entry = self.entries.remove(path)?;
        self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use seal_vfs::VfsPath;

    use super::{DocumentState, DocumentTable};
    use crate::limits::SyncLimits;

    fn path(name: &str) -> VfsPath {
        VfsPath::parse(format!("/ws/{name}.sl")).expect("the path parses")
    }

    #[test]
    fn synced_documents_account_and_release_bytes() {
        let mut table = DocumentTable::default();
        let first = path("first");
        let second = path("second");
        let generation = table.mark_synced(first.clone(), 1, 100, true);
        assert_eq!(table.state(&first), DocumentState::Synced);
        assert_eq!(table.generation(&first), generation);
        assert_eq!(table.total_bytes(), 100);
        table.mark_synced(first.clone(), 2, 120, false);
        assert_eq!(table.generation(&first), generation);
        assert_eq!(table.total_bytes(), 120);
        table.mark_synced(second.clone(), 1, 80, true);
        assert_eq!(table.active_count(), 2);
        assert_eq!(table.total_bytes(), 200);
        assert!(table.close(&second).is_some());
        assert_eq!(table.state(&second), DocumentState::Closed);
        assert_eq!(table.total_bytes(), 120);
    }

    #[test]
    fn a_failure_warns_once_per_transition_and_releases_bytes() {
        let mut table = DocumentTable::default();
        let file = path("main");
        table.mark_synced(file.clone(), 1, 50, true);
        let first = table.mark_failed(file.clone(), DocumentState::Desynchronized, None);
        assert!(first.notify);
        assert!(first.had_overlay);
        assert_eq!(table.total_bytes(), 0);
        assert_eq!(table.state(&file), DocumentState::Desynchronized);
        let repeated = table.mark_failed(file.clone(), DocumentState::Desynchronized, None);
        assert!(
            !repeated.notify,
            "the same failure does not repeat the warning"
        );
        let changed = table.mark_failed(file.clone(), DocumentState::RejectedTooLarge, None);
        assert!(changed.notify, "a different failure warns");
        table.mark_synced(file.clone(), 2, 10, true);
        let again = table.mark_failed(file, DocumentState::Desynchronized, None);
        assert!(again.notify, "recovery re-arms the warning");
    }

    #[test]
    fn open_and_overlay_limits_are_checked_against_accounting() {
        let limits = SyncLimits {
            max_open_documents: 1,
            max_total_overlay_bytes: 100,
            max_document_bytes: 100,
            ..SyncLimits::default()
        };
        let mut table = DocumentTable::default();
        let first = path("first");
        let second = path("second");
        assert!(!table.at_document_limit(&first, &limits));
        table.mark_synced(first.clone(), 1, 60, true);
        assert!(table.at_document_limit(&second, &limits));
        assert!(!table.at_document_limit(&first, &limits));
        assert!(!table.exceeds_overlay_budget(&first, 100, &limits));
        assert!(table.exceeds_overlay_budget(&first, 101, &limits));
        assert!(table.exceeds_overlay_budget(&second, 41, &limits));
        assert!(!table.exceeds_overlay_budget(&second, 40, &limits));
    }
}
