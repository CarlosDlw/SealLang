//! The incremental analysis database for the Seal language server.
//!
//! This crate is the only place where the language server touches the
//! compiler: [`compiler`](self) converts file text into a [`Parse`] value
//! (syntax tree, diagnostics, and the symbol table) and the compiler's source
//! map never escapes the conversion. That isolation is deliberate: a span is
//! file-relative, and the analysis never depends on the compiler's global
//! position space.
//!
//! # Query graph
//!
//! ```text
//! file text (input, durability LOW) + project model (input, MEDIUM)
//!   -> parse_file(file) -> Arc<Parse>
//!   -> project_facts(project) -> Arc<ProjectFacts>
//!        package facts          -> Arc<HeaderFacts>
//!        located header errors  -> Arc<HeaderDiagnostics>
//! ```
//!
//! One query lowers the whole plan and answers every package, because the
//! compiler's header phase lowers the whole plan anyway. The public methods
//! select one package from the memoized result.
//!
//! The graph grows one query per milestone (item tree, signatures, bodies,
//! inference) without changing the shape of the database or the way the server
//! drives it. Values are memoized across revisions: a query re-executes only
//! when an input it read changed.
//!
//! # File identity
//!
//! One file has one identity: the VFS [`FileId`](seal_vfs::FileId). The parser
//! builds every span with that id, so a diagnostic produced by a package-wide
//! lowering resolves back to the file the editor knows without a side table.
//! [`span_file`] is the conversion, and it is injective for the process because
//! the VFS never reuses an id.
//!
//! # Equality and positions
//!
//! Header values compare by meaning. [`HeaderFacts`] contains no span,
//! `DefId`, `ModuleId`, or `TyId`: a declaration is keyed by its file, kind,
//! name, and ordinal, an import by its target key, and a module by its path. A
//! body edit therefore produces equal facts, salsa backdates them, and module
//! scopes stay valid. A body value is different: it keeps absolute spans,
//! because diagnostics and editor ranges are positions in one revision's text.
//! The analysis never replays a body result against newer text and never remaps
//! spans; a body that an edit moved is recomputed. The trigger to revisit this
//! decision (D-G2.7) is the measured cost of rechecking moved bodies, not an
//! assumption. See [`RootDatabase`] and the crate's tests for the contract.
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
//! File text is written at [`salsa::Durability::LOW`]. The project model is
//! written at `MEDIUM`: an edit does not revalidate it, and a manifest change
//! does. The standard library and dependency sources will be written at
//! `HIGH`/`MEDIUM` in a later milestone, which keeps an edit from revalidating
//! them.

#![warn(missing_docs)]

mod compiler;
mod db;
mod diagnostic;
mod parse;
mod project;
mod semantic;

pub use db::{Db, FileText, RootDatabase, span_file};
pub use diagnostic::{Diagnostic, Severity};
pub use parse::Parse;
pub use project::{Dependency, Package, PackageFile, Prelude, Project, ProjectError};
pub use seal_def::{DefKind, Visibility};
pub use seal_version::Edition;
pub use semantic::{
    Declaration, FileImports, HeaderDiagnostics, HeaderFacts, Import, Imported, ItemKey,
    LocatedDiagnostic, ModuleFacts, ModuleRef, ModuleScope, Namespace,
};
