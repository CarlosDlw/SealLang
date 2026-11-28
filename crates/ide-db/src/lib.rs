//! The incremental analysis database for the Seal language server.
//!
//! This crate is the only place where the language server touches the
//! compiler: [`compiler`](self) converts file text into a [`Parse`] value
//! (syntax tree, diagnostics, and the symbol table) and the compiler's source
//! map never escapes the conversion. That isolation is deliberate: when the
//! compiler's spans become file-relative (design D3), only the adapter changes.
//!
//! # Query graph
//!
//! ```text
//! file text (input, durability LOW)
//!   -> parse_file(file) -> Arc<Parse>
//! ```
//!
//! The graph grows one query per milestone (item tree, module scopes,
//! signatures, bodies, inference) without changing the shape of the database or
//! the way the server drives it. Values are memoized across revisions: a query
//! re-executes only when an input it read changed.
//!
//! # Snapshots and cancellation
//!
//! [`RootDatabase`] is cheap to clone. A worker clones it to obtain an
//! immutable snapshot; the main loop keeps writing through the original.
//! Starting a write cancels outstanding queries, which unwind with
//! [`salsa::Cancelled`]; the feature boundary catches that and reports the
//! request as stale.
//!
//! # Durability
//!
//! File text is written at [`salsa::Durability::LOW`]. The standard library and
//! dependency sources will be written at `HIGH`/`MEDIUM` in a later milestone,
//! which keeps an edit from revalidating them.

#![warn(missing_docs)]

mod compiler;
mod db;
mod diagnostic;
mod parse;

pub use db::{Db, FileText, RootDatabase};
pub use diagnostic::{Diagnostic, Severity};
pub use parse::Parse;
