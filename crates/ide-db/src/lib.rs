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
//! workspace input (file table + project model)
//!   -> file_data(file) -> FileData
//!   -> parse_file(file) -> Arc<Parse>
//!   -> project_facts(workspace) -> Arc<ProjectFacts>
//!        package facts          -> Arc<HeaderFacts>
//!        located header errors  -> Arc<HeaderDiagnostics>
//!   -> file_body_lowering(workspace, file) -> diagnostics + body documents
//! ```
//!
//! One query lowers the whole plan and answers every package, because the
//! compiler's header phase lowers the whole plan anyway. The public methods
//! select one package from the memoized result.
//!
//! The body query builds the package's declaration table once and type-checks
//! only the bodies whose owner span belongs to the requested file. A closure is
//! checked by the expression that creates it, and a trait default body is
//! checked on its own. The query keeps absolute spans, because an editor range
//! is a position in one revision's text; an edit that moves a body recomputes
//! it instead of remapping the old result. The whole-package HIR is an interim
//! cost: the type checker reads signatures from lowered bodies, so the query
//! cannot lower only the requested file yet. The item-tree growth path removes
//! that cost without changing this API.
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
//! request as stale. Request guards from `seal-cancel` also stop long lowering,
//! type-checking, and semantic fact collection at bounded checkpoints before a
//! value is memoized, so cancelled and deadline-expired results never populate
//! the semantic cache. See `docs/lsp.md` for precedence and cache rules.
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
mod expansion_diagnostics;
mod parse;
mod project;
mod semantic;
mod workspace;

pub use db::{Db, RootDatabase, span_file};
pub use diagnostic::{
    Applicability, Diagnostic, DiagnosticTag, Expansion, RelatedDiagnostic, Severity, Suggestion,
    SuggestionEdit,
};
pub use parse::Parse;
pub use project::{Dependency, Package, PackageFile, Prelude, Project, ProjectError};
pub use seal_def::{DefKind, Deprecation, Visibility};
pub use seal_hir::ModulePath;
pub use seal_version::Edition;
pub use semantic::{
    CallExpansionFacts, CallFacts, ConstUseFacts, DeclKey, DeclKind, Declaration, DeprecationFacts,
    Dispatch, ExpansionFacts, ExpansionFile, ExpansionFiles, Export, ExpressionCategory,
    ExpressionFacts, FieldFacts, FileBodyDiagnostics, FileImports, FileSemantics, GeneratedFrom,
    GeneratedToken, GenericArgumentFacts, HeaderDiagnostics, HeaderFacts, Import, Imported,
    ItemFacts, ItemKey, LayoutFacts, LocalBindingMode, LocalCaptureStorage, LocalFacts, LocalKind,
    LocatedDiagnostic, MacroFacts, MacroParameterFacts, MacroSignatureFacts, MemberFacts,
    MemberKind, MemberParamFacts, MethodFacts, ModuleFacts, ModuleRef, ModuleScope, Namespace,
    Origin, PackageSemantics, ParameterBrackets, PatternHintFacts, ProducedFacts,
    RenderedSignature, ReturnFacts, ReturnKind, SemanticCache, SemanticCacheStats,
    SemanticSnapshot, SignatureFacts, SignatureParameterFacts, SupermacroCallFacts, TokenOrigin,
    VariantFacts,
};
pub use workspace::{FileData, workspace_files_from_vfs};
