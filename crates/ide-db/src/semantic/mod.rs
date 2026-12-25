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

mod anchors;
mod bodies;
mod cache;
mod declaration;
mod diagnostics;
mod expansions;
mod expressions;
mod facts;
mod header_tree;
mod locals;
mod owner;
mod package;
mod semantics;
mod snapshot;
pub(crate) mod values;

use std::sync::Arc;

use seal_hir::PackagePlan;
use seal_vfs::FileId;

use crate::Parse;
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
pub use locals::{LocalBindingMode, LocalCaptureStorage, LocalFacts, LocalKind, PatternHintFacts};
pub(crate) use package::{
    header_expansions_query, package_facts_query, package_header_diagnostics_query,
};
pub(crate) use semantics::{file_semantics_query, package_semantics_query, synthetic_package};
pub use snapshot::{
    CallExpansionFacts, CallFacts, ConstUseFacts, DeprecationFacts, Dispatch, ExpansionFacts,
    FieldFacts, FileSemantics, GenericArgumentFacts, ItemFacts, LayoutFacts, MacroFacts,
    MacroParameterFacts, MacroSignatureFacts, MemberFacts, MemberParamFacts, MethodFacts, Origin,
    PackageSemantics, ParameterBrackets, ProducedFacts, RenderedSignature, ReturnFacts, ReturnKind,
    SemanticSnapshot, SignatureFacts, SignatureParameterFacts, SupermacroCallFacts, VariantFacts,
};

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
}

impl ProjectFacts {
    /// Returns the results of `package`, when the project names it.
    #[cfg(test)]
    pub(crate) fn get(&self, package: usize) -> Option<&PackageFacts> {
        self.packages.get(package)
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

/// The plan, trees, and file tables shared by the value evaluator.
pub(crate) struct Prepared {
    plan: PackagePlan,
    /// Parsed files behind their query cache entries. Lowering borrows their
    /// trees, so preparing a package never clones an AST.
    asts: Vec<(seal_span::FileId, Arc<Parse>)>,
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
    for package in &model.packages {
        for file in &package.files {
            let span = span_file(file.file);
            span_files.push((span, file.file));
            db.file(file.file)?;
            let parse = parse_workspace_file(db, workspace, file.file)?;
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
#[cfg(test)]
fn register_files(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    session: &seal_session::Session,
) {
    use std::collections::BTreeMap;

    use seal_span::FileName;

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
    let Some(model) = workspace.project(db).as_deref() else {
        return Arc::new(ProjectFacts::default());
    };
    let mut packages = Vec::with_capacity(model.packages.len());
    for package in 0..model.packages.len() {
        let facts = package_facts_query(db, workspace, package as u32)
            .unwrap_or_else(|| Arc::new(HeaderFacts::empty(false)));
        let diagnostics = package_header_diagnostics_query(db, workspace, package as u32)
            .unwrap_or_else(|| Arc::new(HeaderDiagnostics::empty(false)));
        packages.push(PackageFacts { facts, diagnostics });
    }
    Arc::new(ProjectFacts { packages })
}

#[cfg(test)]
mod tests;
