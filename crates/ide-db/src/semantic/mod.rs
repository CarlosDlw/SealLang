//! The package semantic layer: header facts and located diagnostics.
//!
//! The compiler's header phase produces both a position-free value (module
//! tree, scopes, imports) and a position-bearing one (diagnostics). The two are
//! translated here and memoized together: one lowering of the whole plan feeds
//! every package of the project, so asking for a second package never lowers
//! the plan again.
//!
//! The facts are keyed by [`ModulePath`](seal_hir::ModulePath) and
//! [`ItemKey`], never by `DefId` or `ModuleId`, so a body edit produces an
//! equal value and salsa backdates it. Diagnostics keep the compiler's ranges,
//! which belong to one revision's text; they are a separate public value, and
//! no position-free query depends on them. Bodies are not part of this graph:
//! a body keeps absolute spans and is recomputed when an edit moves it; see
//! the crate documentation for the decision (D-G2.7).

mod bodies;
mod cache;
mod declaration;
mod diagnostics;
mod expansions;
mod expressions;
mod facts;
mod locals;
mod snapshot;
pub(crate) mod values;

use std::collections::BTreeMap;
use std::sync::Arc;

use seal_hir::PackagePlan;
use seal_span::FileName;
use seal_ty::{CAbiProperties, TyCtxt};
use seal_vfs::FileId;

use crate::Parse;
use crate::compiler::Recording;
use crate::db::{Db, parse_workspace_file, span_file};
use crate::project::Project;
use crate::workspace::WorkspaceInput;

pub use bodies::FileBodyDiagnostics;
pub(crate) use bodies::{BodyLowering, file_body_lowering};
pub(crate) use cache::SemanticStamp;
pub use cache::{SemanticCache, SemanticCacheStats};
pub use declaration::{
    DeclKey, DeclKind, Declaration, ItemKey, MemberKind, ModuleScope, Namespace,
};
pub use diagnostics::{HeaderDiagnostics, LocatedDiagnostic};
pub use expansions::{ExpansionFile, ExpansionFiles, GeneratedFrom, GeneratedToken, TokenOrigin};
pub use expressions::{ExpressionCategory, ExpressionFacts};
pub use facts::{Export, FileImports, HeaderFacts, Import, Imported, ModuleFacts, ModuleRef};
pub use locals::{LocalBindingMode, LocalCaptureStorage, LocalFacts, LocalKind};
pub use snapshot::{
    CallExpansionFacts, CallFacts, ConstUseFacts, DeprecationFacts, Dispatch, ExpansionFacts,
    FieldFacts, FileSemantics, GenericArgumentFacts, ItemFacts, LayoutFacts, MacroFacts,
    MacroParameterFacts, MacroSignatureFacts, MemberFacts, MemberParamFacts, MethodFacts, Origin,
    PackageSemantics, ParameterBrackets, ProducedFacts, RenderedSignature, ReturnFacts, ReturnKind,
    SemanticSnapshot, SignatureFacts, SignatureParameterFacts, SupermacroCallFacts, VariantFacts,
};
pub(crate) use snapshot::{file_semantics_query, package_semantics_query};

use facts::SpanFiles;

/// Returns whether the body owned by `owner` has a node whose span lies in `file`.
///
/// A body-phase expansion lives inside the body of a declaration written in a
/// real file, so the owner's own span names that real file while the generated
/// expressions and statements name the generated document. A feature of the
/// generated document includes the owner body when any part of it lies there.
pub(crate) fn body_touches_file(
    hir: &seal_hir::Hir,
    files: &SpanFiles,
    owner: seal_def::DefId,
    file: FileId,
) -> bool {
    let Some(body_id) = hir.body_id_of(owner) else {
        return false;
    };
    let body = hir.body(body_id);
    body.exprs()
        .iter()
        .any(|expr| files.get(expr.span.file()) == file)
        || body
            .stmts()
            .iter()
            .any(|stmt| files.get(stmt.span.file()) == file)
}

/// The header results of every package of one project.
///
/// A project's packages are lowered once, because the compiler lowers the whole
/// plan to answer any of them. Each package keeps its own shared value, so a
/// caller that asks for one package does not clone its facts or diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectFacts {
    packages: Vec<PackageFacts>,
    expansions: Arc<ExpansionFiles>,
}

impl ProjectFacts {
    /// Returns the results of `package`, when the project names it.
    pub(crate) fn get(&self, package: usize) -> Option<&PackageFacts> {
        self.packages.get(package)
    }

    /// Returns the documents the macro expansions produced.
    pub(crate) fn expansions(&self) -> &Arc<ExpansionFiles> {
        &self.expansions
    }

    /// Returns the number of packages with results.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.packages.len()
    }
}

/// The header results of one package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackageFacts {
    pub(crate) facts: Arc<HeaderFacts>,
    pub(crate) diagnostics: Arc<HeaderDiagnostics>,
}

impl PackageFacts {
    fn empty(complete: bool) -> Self {
        Self {
            facts: Arc::new(HeaderFacts::empty(complete)),
            diagnostics: Arc::new(HeaderDiagnostics::empty(complete)),
        }
    }
}

/// The plan, trees, and file tables shared by the header and body queries.
pub(crate) struct Prepared {
    plan: PackagePlan,
    /// Parsed files behind their query cache entries. Lowering borrows their
    /// trees, so preparing a package never clones an AST.
    asts: Vec<(seal_span::FileId, Arc<Parse>)>,
    lengths: BTreeMap<FileId, u32>,
    owners: BTreeMap<FileId, usize>,
    files: SpanFiles,
}

/// Builds the plan and parses every file the project names.
///
/// Returns `None` when the database lacks the input of a planned file: lowering
/// a subset would describe a program the project never named.
///
/// Every named file is also registered in the session's source map, at the id
/// its spans carry. The macro host lexes an item from the text the map holds,
/// so an unregistered file would be an expansion the analysis cannot read. A
/// VFS id the project does not name still owns an index, so it is filled with an
/// empty entry: every real file then keeps exactly its own id.
pub(crate) fn prepare(db: &dyn Db, workspace: WorkspaceInput, model: &Project) -> Option<Prepared> {
    let plan = model.to_plan(db.symbols());
    let mut asts: Vec<(seal_span::FileId, Arc<Parse>)> = Vec::new();
    let mut span_files = Vec::new();
    let mut lengths: BTreeMap<FileId, u32> = BTreeMap::new();
    let mut owners: BTreeMap<FileId, usize> = BTreeMap::new();
    for (index, package) in model.packages.iter().enumerate() {
        for file in &package.files {
            let span = span_file(file.file);
            span_files.push((span, file.file));
            db.file(file.file)?;
            let parse = parse_workspace_file(db, workspace, file.file)?;
            lengths.insert(file.file, parse.text_len);
            owners.insert(file.file, index);
            asts.push((span, parse));
        }
    }

    // A diagnostic without a location belongs to the primary package's entry
    // point. A permissive model may not mark one, so fall back to the first file
    // of the primary package and then to the first file of the project; the
    // caller guarantees that at least one file exists.
    let primary = model
        .packages
        .get(model.primary)
        .and_then(|package| {
            package
                .files
                .iter()
                .find(|file| file.primary)
                .or_else(|| package.files.first())
        })
        .or_else(|| {
            model
                .packages
                .iter()
                .flat_map(|package| package.files.iter())
                .find(|file| file.primary)
        })
        .or_else(|| {
            model
                .packages
                .iter()
                .flat_map(|package| package.files.iter())
                .next()
        })
        .map(|file| file.file)?;
    Some(Prepared {
        plan,
        asts,
        lengths,
        owners,
        files: SpanFiles::new(span_files, primary),
    })
}

/// Registers every named file in the session's source map at the id its spans
/// carry.
///
/// The macro host reads an item's tokens out of this map, so an unregistered
/// file is an expansion that cannot run. Ids are dense in the VFS, so an id the
/// project does not name still owns an index; it is filled with an empty entry
/// and every real file then keeps its own.
fn register_files(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    session: &seal_session::Session,
) {
    // The ordered map deduplicates files named by more than one package and
    // keeps registration sorted by file id. Text handles stay shared.
    let files = workspace.files(db);
    let mut named: BTreeMap<FileId, Arc<str>> = BTreeMap::new();
    for package in &model.packages {
        for file in &package.files {
            if named.contains_key(&file.file) {
                continue;
            }
            let Some(data) = files.get(&file.file) else {
                continue;
            };
            named.insert(file.file, Arc::clone(&data.text));
        }
    }
    let map = session.source_map();
    let mut next = 0;
    for (id, text) in named {
        while next < id.as_usize() {
            let _ =
                map.add_file_distinct_shared(FileName::virtual_name("<removed>"), Arc::from(""));
            next += 1;
        }
        let registered = map.add_file_distinct_shared(
            FileName::virtual_name(format!("file{}", id.as_usize())),
            text,
        );
        debug_assert_eq!(registered.ok().map(|id| id.as_usize()), Some(id.as_usize()));
        next += 1;
    }
}

/// The header phase of one project, memoized per revision.
///
/// This is the only tracked query over the compiler. It reads the project model
/// and every file's parse; a text edit re-runs it, and it backdates when the
/// resulting values compare equal (a body edit does).
#[salsa::tracked]
pub(crate) fn project_facts(db: &dyn Db, workspace: WorkspaceInput) -> Arc<ProjectFacts> {
    Arc::new(lower(db, workspace))
}

/// The owned result of one lowering that ran the macro host.
///
/// The lowering creates its own session: it holds the string table, the source
/// map, the diagnostics, and the target, and it outlives the tree because
/// generated documents live in its map until the caller has collected them.
pub(crate) struct Lowered {
    /// The lowered tree.
    pub(crate) hir: seal_hir::Hir,
    /// The span-space files, generated documents included.
    pub(crate) files: SpanFiles,
    /// The documents the expansions produced.
    pub(crate) expansions: Arc<ExpansionFiles>,
    /// Diagnostics emitted before the first body of a body-scope lowering.
    header_diagnostics: Vec<seal_diagnostics::Diagnostic>,
    session: seal_session::Session,
    recorder: Recording,
}

impl Lowered {
    /// Returns the diagnostic context the lowering reported to.
    pub(crate) fn diag(&self) -> &seal_diagnostics::DiagCtxt {
        self.session.diag()
    }

    /// Takes the header diagnostics collected before the body phase.
    pub(crate) fn take_header_diagnostics(&mut self) -> Vec<seal_diagnostics::Diagnostic> {
        std::mem::take(&mut self.header_diagnostics)
    }

    /// Takes the diagnostics the lowering recorded after the header checkpoint.
    pub(crate) fn take_diagnostics(&self) -> Vec<seal_diagnostics::Diagnostic> {
        self.recorder.take()
    }
}

/// What a caller of [`lower_headers`] reads from the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoweringScope {
    /// Declarations only: the item fixed point runs and no other body does.
    Declarations,
    /// Declarations and every body of the package.
    Bodies,
    /// Declarations and only the bodies declared in `FileId`.
    ///
    /// A real file analysis reads the facts and diagnostics of that file only,
    /// so every other package file keeps its bodies out of the lowering. A
    /// synthetic document uses [`Self::Bodies`] because its generated owners
    /// are discovered from the lowered bodies themselves.
    FileBodies(FileId),
}

/// Lowers a project's headers with a macro host installed.
///
/// Every lowering path calls this function — the header facts, the per-file
/// snapshot, and the compact package facts — so a generated item exists in all
/// three and no path can lower a package without the engine. The session is
/// built per revision, so one revision is one unit of work with one diagnostic
/// trail.
///
/// The scope separates what a caller reads. The header facts and the compact
/// package values are declarations, so they skip the bodies: an edit no header
/// fact depends on then pays for the header, not for rechecking the package.
/// A snapshot reads bodies and asks for them.
///
/// The session runs the engine in editor mode
/// ([`seal_session::MacroSpans::Expansion`]): each expansion becomes a
/// document of its own and its produced tokens carry ranges into it.
pub(crate) fn lower_headers(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    prepared: &Prepared,
    ty_ctxt: TyCtxt,
    scope: LoweringScope,
) -> Option<Lowered> {
    let _header = seal_metrics::Timer::start(seal_metrics::Stage::Header);
    let recorder = Recording::default();
    let session = seal_session::Session::with_emitter(
        seal_session::Options {
            macro_spans: seal_session::MacroSpans::Expansion,
            ..seal_session::Options::default()
        },
        Some(Box::new(recorder.clone())),
    )
    .ok()?
    .share_interner(Arc::clone(db.symbols()));
    register_files(db, workspace, model, &session);
    let registered = session.source_map().len();
    let timings = seal_macro_host::timings::MacroTimings::disabled();
    let mut host = seal_macro_host::DefinitionHost::new(&session, "ide", &timings);
    let mut header_diagnostics = Vec::new();
    let hir = {
        let views: Vec<(seal_span::FileId, &seal_ast::Ast)> = prepared
            .asts
            .iter()
            .map(|(span, parse)| (*span, parse.ast.as_ref()))
            .collect();
        let headers = seal_hir::lower_package_headers_in_arena_with_host_borrowed(
            &prepared.plan,
            &views,
            session.diag(),
            db.symbols().as_ref(),
            ty_ctxt,
            &mut host,
        );
        match scope {
            LoweringScope::Declarations => headers.into_declarations(),
            LoweringScope::Bodies => {
                headers.finish_selected(|| header_diagnostics = recorder.take(), |_, _| true)
            }
            LoweringScope::FileBodies(file) => {
                let span = crate::db::span_file(file);
                headers.finish_selected(
                    || header_diagnostics = recorder.take(),
                    |hir, owner| hir.definitions().get(owner).file == Some(span),
                )
            }
        }
    };
    let mut files = prepared.files.clone();
    let expansions = Arc::new(expansions::collect(
        &hir,
        session.source_map(),
        registered,
        &mut files,
    ));
    Some(Lowered {
        hir,
        files,
        expansions,
        header_diagnostics,
        session,
        recorder,
    })
}

/// Lowers the header phase and translates both results for every package.
fn lower(db: &dyn Db, workspace: WorkspaceInput) -> ProjectFacts {
    let Some(model) = workspace.project(db).as_deref() else {
        return ProjectFacts::default();
    };
    if model.packages.is_empty() {
        return ProjectFacts::default();
    }
    // `Lowering` needs at least one unit. A project whose packages declare no
    // file has no scope to answer, and skipping the compiler keeps it from
    // panicking on an empty plan.
    if model
        .packages
        .iter()
        .all(|package| package.files.is_empty())
    {
        return ProjectFacts {
            packages: model
                .packages
                .iter()
                .map(|_| PackageFacts::empty(true))
                .collect(),
            expansions: Arc::default(),
        };
    }

    let Some(prepared) = prepare(db, workspace, model) else {
        return ProjectFacts {
            packages: model
                .packages
                .iter()
                .map(|_| PackageFacts::empty(false))
                .collect(),
            expansions: Arc::default(),
        };
    };
    let Some(lowered) = lower_headers(
        db,
        workspace,
        model,
        &prepared,
        TyCtxt::with_c_abi(CAbiProperties::default()),
        LoweringScope::Declarations,
    ) else {
        return ProjectFacts {
            packages: model
                .packages
                .iter()
                .map(|_| PackageFacts::empty(false))
                .collect(),
            expansions: Arc::default(),
        };
    };
    let mut lengths = prepared.lengths.clone();
    let mut owners = prepared.owners.clone();
    for expansion in lowered.expansions.files() {
        lengths.insert(expansion.file, expansion.len());
        owners.insert(expansion.file, expansion.package);
    }
    let entries = diagnostics::locate(lowered.take_diagnostics(), &lowered.files, &lengths);
    let diagnostics = diagnostics::group(entries, &owners, model.packages.len(), true);
    let packages = model
        .packages
        .iter()
        .enumerate()
        .map(|(index, _)| PackageFacts {
            facts: Arc::new(facts::build(
                &lowered.hir,
                &lowered.files,
                &lowered.expansions,
                db.symbols().as_ref(),
                index,
                true,
            )),
            diagnostics: Arc::new(diagnostics[index].clone()),
        })
        .collect();

    ProjectFacts {
        packages,
        expansions: Arc::clone(&lowered.expansions),
    }
}

#[cfg(test)]
mod tests;
