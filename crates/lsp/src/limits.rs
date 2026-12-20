//! Centralized limits for untrusted document input and open overlays.
//!
//! Every size or count checked at the document boundary comes from here so
//! validation, accounting, status, and tests agree on the same numbers. The
//! effective values are exposed in `seal/session/status` under `documents`; the
//! recovery contract and benchmark lanes are documented in `docs/lsp.md`.

/// The largest document the server accepts, after byte-order-mark stripping.
pub(crate) const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

/// The largest source file the workspace loader reads from disk.
pub(crate) const MAX_SOURCE_BYTES: u64 = MAX_DOCUMENT_BYTES as u64;

/// The most open documents the server tracks at once.
pub(crate) const MAX_OPEN_DOCUMENTS: usize = 512;

/// The most bytes all open overlays may occupy together.
pub(crate) const MAX_TOTAL_OVERLAY_BYTES: usize = 128 * 1024 * 1024;

/// The most content changes one notification may carry.
pub(crate) const MAX_CHANGES_PER_NOTIFICATION: usize = 4096;

/// The most change text bytes one notification may carry, including the
/// per-change accounting overhead.
pub(crate) const MAX_CHANGE_BYTES_PER_NOTIFICATION: usize = 16 * 1024 * 1024;

/// The accounting overhead added for each content change before its text.
pub(crate) const CHANGE_OVERHEAD_BYTES: usize = 64;

/// The limits a document synchronization path enforces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SyncLimits {
    /// The largest single document, after byte-order-mark stripping.
    pub(crate) max_document_bytes: usize,
    /// The most open documents tracked at once.
    pub(crate) max_open_documents: usize,
    /// The most bytes all open overlays may occupy together.
    pub(crate) max_total_overlay_bytes: usize,
    /// The most content changes one notification may carry.
    pub(crate) max_changes_per_notification: usize,
    /// The most change text bytes one notification may carry.
    pub(crate) max_change_bytes_per_notification: usize,
    /// The accounting overhead added for each content change.
    pub(crate) change_overhead_bytes: usize,
}

impl Default for SyncLimits {
    fn default() -> Self {
        Self {
            max_document_bytes: MAX_DOCUMENT_BYTES,
            max_open_documents: MAX_OPEN_DOCUMENTS,
            max_total_overlay_bytes: MAX_TOTAL_OVERLAY_BYTES,
            max_changes_per_notification: MAX_CHANGES_PER_NOTIFICATION,
            max_change_bytes_per_notification: MAX_CHANGE_BYTES_PER_NOTIFICATION,
            change_overhead_bytes: CHANGE_OVERHEAD_BYTES,
        }
    }
}
