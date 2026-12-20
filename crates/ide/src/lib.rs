//! Editor-facing analysis for the Seal language server.
//!
//! This crate turns byte offsets and syntax trees into plain data an editor can
//! consume: document symbols, diagnostics, hover, definition, declaration, and
//! type definition, and (in later milestones) completion and refactoring. It
//! never knows the wire protocol: every type here is a plain value with public
//! fields, and the protocol crate converts it to `lsp-types`.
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
//! an answer, not a crash. The same token carries soft and hard deadline budgets:
//! an expired feature stops at the next checkpoint and never stores a partial
//! result. The server maps [`Cancelled::Requested`], [`Cancelled::Stale`], and
//! [`Cancelled::Deadline`] to distinct protocol errors; see `docs/lsp.md`.
//!
//! # Locality
//!
//! A request computes only the files it needs. Editing one file does not
//! reparse another: the database memoizes each file's parse independently.
//!
//! # Project and semantics
//!
//! [`AnalysisHost::set_project`] installs the package model the server owns.
//! From it the database answers the header-level features: [`Analysis::module_scope`]
//! gives the declarations of the module a file belongs to, and
//! [`Analysis::header_diagnostics`] gives the module-graph, duplicate-name,
//! import, and re-export diagnostics of that file. [`Analysis::definition`],
//! [`Analysis::declaration`], [`Analysis::type_definition`], and
//! [`Analysis::hover`] resolve one name at one offset through the same facts and
//! the parsed text. Every answer is a plain value with resolved names, so no
//! interner or compiler type crosses into the protocol layer.
//!
//! A file's identity is its VFS [`FileId`](seal_vfs::FileId), shared with the
//! compiler's span space. Module scopes carry no positions: a body edit that
//! moves text produces equal scopes and reuses the memo. Header diagnostics and
//! declaration locations do carry ranges, so they are their own query over the
//! revision's text. Bodies keep absolute spans and are recomputed when an edit
//! moves them; there is no span remapping and no position-free body fingerprint.

#![warn(missing_docs)]

mod analysis;
mod builtins;
mod cache;
mod cancel;
mod completion;
mod diagnostics;
mod expansions;
mod facts;
mod folding;
mod host;
mod hover;
mod inlay_hints;
mod language;
mod lex;
mod local_scopes;
mod macros;
mod navigation;
mod resolve;
mod scopes;
mod selection;
mod signature;
mod stamp;
mod symbol_kind;
mod symbols;
mod tokens;
mod view;

pub use analysis::Analysis;
pub use cancel::{Cancellable, CancellationToken, Cancelled};
pub use completion::{
    CANDIDATE_LIMIT, CompletionInsert, CompletionItem, CompletionKind, CompletionLabelDetail,
    CompletionOptions, CompletionOrigin, CompletionResult, CompletionTarget, CompletionTextEdit,
    DEFAULT_MAX_ITEMS, MAX_ITEMS,
};
pub use diagnostics::{
    Applicability, Diagnostic, DiagnosticTag, Expansion, RelatedDiagnostic, Severity, Suggestion,
    SuggestionEdit,
};
pub use expansions::{ExpansionPath, ExpansionStep, ExpansionTarget};
pub use folding::{FoldingKind, FoldingRange};
pub use host::AnalysisHost;
pub use hover::{
    ExpansionFact, GeneratedIn, Hover, HoverAction, HoverActionKind, HoverCode, HoverDeprecation,
    HoverDocs, HoverEntry, HoverFact, HoverKind, HoverSection, HoverSubject, LayoutFact,
    Mutability, Origin, Resolution, SectionTitle,
};
pub use inlay_hints::{InlayHint, InlayHintCategory, InlayHintKind, InlayHintViewport, InlayHints};
pub use navigation::NavigationTarget;
pub use scopes::{
    FileImport, FileImportKind, FileImportTarget, ModuleScope, Namespace, ScopeEntry,
};
pub use seal_ide_db::{
    Dependency, Edition, Package, PackageFile, Prelude, Project, ProjectError, Visibility,
};
pub use signature::{Parameter, Signature, SignatureHelp};
pub use stamp::AnalysisStamp;
pub use symbol_kind::SymbolKind;
pub use symbols::DocumentSymbol;
pub use tokens::{SemanticToken, SemanticTokenKind, TokenModifiers};
pub use view::SnapshotHandle;
