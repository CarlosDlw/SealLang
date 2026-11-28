//! Editor-facing analysis for the Seal language server.
//!
//! This crate turns byte offsets and syntax trees into plain data an editor can
//! consume: document symbols, diagnostics, and (in later milestones) hover,
//! navigation, completion, and refactoring. It never knows the wire protocol:
//! every type here is a plain value with public fields, and the protocol crate
//! converts it to `lsp-types`.
//!
//! # Snapshots
//!
//! [`AnalysisHost`] owns the mutable world on the main thread; [`Analysis`] is a
//! cheap immutable snapshot a worker reads. Applying a change to the host
//! creates a new revision and leaves running snapshots on their own revision,
//! which is what keeps a request from observing half of an edit.
//!
//! # Cancellation
//!
//! Every feature takes a [`CancellationToken`] and returns [`Cancellable`].
//! A worker checks the token between expensive steps; a stale revision unwinds
//! through salsa and is reported as [`Cancelled::Stale`]. A cancelled request is
//! an answer, not a crash.
//!
//! # Locality
//!
//! A request computes only the files it needs. Editing one file does not
//! reparse another: the database memoizes each file's parse independently.

#![warn(missing_docs)]

mod analysis;
mod cancel;
mod diagnostics;
mod host;
mod symbol_kind;
mod symbols;

pub use analysis::Analysis;
pub use cancel::{Cancellable, CancellationToken, Cancelled};
pub use diagnostics::{Diagnostic, Severity};
pub use host::AnalysisHost;
pub use symbol_kind::SymbolKind;
pub use symbols::DocumentSymbol;
