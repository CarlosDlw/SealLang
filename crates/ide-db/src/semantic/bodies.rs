//! Body and type-checking diagnostics for one file.
//!
//! The query lowers the package, keeps the header diagnostics apart from the
//! body ones, builds the declaration table once, and type-checks only the bodies
//! whose owner span belongs to the requested file. The whole package's headers
//! are lowered because the type checker reads signatures from them; only the
//! requested file's bodies are lowered. A closure belongs to the expression that
//! creates it, so only the enclosing body checks it. Every other owner is
//! checked on its own, including a local static and a const initializer.
//!
//! Body values keep absolute spans. A body result is valid only for the
//! revision that produced it; nothing is remapped or reused after an edit moves
//! the text. The per-file query returns all three views of the same lowering:
//! header diagnostics, body diagnostics, and their merged frontend list, so a
//! consumer reads header and body facts without lowering a second time.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
// The generated helper is not const-evaluated on the supported compiler.
#![allow(clippy::incompatible_msrv)]

use std::sync::Arc;

use seal_hir::BodyKind;
use seal_ty::CAbiProperties;
use seal_ty::TyCtxt;
use seal_vfs::FileId;

use super::diagnostics::{self, HeaderDiagnostics, LocatedDiagnostic};
use super::{ExpansionFiles, prepare};
use crate::db::{Db, FileText, ProjectModel};

/// The pointer width used by the IDE type checker.
///
/// The analysis lowers with the default C ABI (LP64), so the C scalar names and
/// `isize`/`usize` ranges use the same width. A workspace target option can make
/// this per package when targets become part of the IDE project model.
const POINTER_WIDTH: u8 = 64;

/// The body and type-checking diagnostics of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileBodyDiagnostics {
    entries: Vec<LocatedDiagnostic>,
    complete: bool,
}

impl FileBodyDiagnostics {
    pub(crate) fn empty(complete: bool) -> Self {
        Self {
            entries: Vec::new(),
            complete,
        }
    }

    /// Returns whether every file the project names had an input.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Returns every diagnostic in range order.
    pub fn entries(&self) -> &[LocatedDiagnostic] {
        &self.entries
    }

    /// Returns the diagnostics located in `file`.
    pub fn for_file(&self, file: FileId) -> impl Iterator<Item = &crate::Diagnostic> + '_ {
        self.entries
            .iter()
            .filter(move |entry| entry.file == file)
            .map(|entry| &entry.diagnostic)
    }

    /// Returns whether the file produced no body diagnostic.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The result of lowering the bodies of one file.
///
/// The diagnostics belong to the requested file. The documents are the
/// body-phase expansions the lowering produced from calls written in that
/// file; the header documents belong to the header query and are not repeated
/// here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BodyLowering {
    /// The body and type-checking diagnostics of the file.
    pub(crate) diagnostics: Arc<FileBodyDiagnostics>,
    /// The header diagnostics located in the file.
    pub(crate) header: Arc<HeaderDiagnostics>,
    /// The header and body diagnostics merged for the file.
    pub(crate) frontend: Arc<FileBodyDiagnostics>,
    /// The body-phase documents produced by calls in the file.
    pub(crate) expansions: Arc<ExpansionFiles>,
}

impl BodyLowering {
    /// Returns a lowering result that could not run.
    fn empty(complete: bool) -> Self {
        Self {
            diagnostics: Arc::new(FileBodyDiagnostics::empty(complete)),
            header: Arc::new(HeaderDiagnostics::empty(complete)),
            frontend: Arc::new(FileBodyDiagnostics::empty(complete)),
            expansions: Arc::new(ExpansionFiles::default()),
        }
    }
}

/// Keeps only `file`'s entries and orders them deterministically.
fn normalize_entries(entries: &mut Vec<LocatedDiagnostic>, file: FileId) {
    entries.retain(|entry| entry.file == file);
    entries.sort_by(|left, right| {
        left.diagnostic
            .range
            .start
            .cmp(&right.diagnostic.range.start)
            .then_with(|| left.diagnostic.range.end.cmp(&right.diagnostic.range.end))
            .then_with(|| left.diagnostic.cmp(&right.diagnostic))
    });
    entries.dedup_by(|left, right| left.file == right.file && left.diagnostic == right.diagnostic);
}

/// Computes the body diagnostics and the body-phase documents of `file`.
#[salsa::tracked]
pub(crate) fn file_body_lowering(
    db: &dyn Db,
    project: ProjectModel,
    file: FileText,
) -> BodyLowering {
    let model = project.model(db);
    let requested = *file.file(db);
    let named = model
        .packages
        .iter()
        .flat_map(|package| package.files.iter())
        .any(|entry| entry.file == requested);
    if !named && !requested.is_synthetic() {
        return BodyLowering::empty(false);
    }
    let Some(prepared) = prepare(db, model) else {
        return BodyLowering::empty(false);
    };
    let scope = if requested.is_synthetic() {
        super::LoweringScope::Bodies
    } else {
        super::LoweringScope::FileBodies(requested)
    };
    let Some(mut lowered) = super::lower_headers(
        db,
        model,
        &prepared,
        TyCtxt::with_c_abi(CAbiProperties::default()),
        scope,
    ) else {
        return BodyLowering::empty(false);
    };
    if model.package_of_file(requested).is_none()
        && lowered.expansions.for_file(requested).is_none()
    {
        return BodyLowering::empty(false);
    }
    let mut lengths = prepared.lengths.clone();
    for expansion in lowered.expansions.files() {
        lengths.insert(expansion.file, expansion.len());
    }
    let header_diagnostics = lowered.take_header_diagnostics();
    let hir = &lowered.hir;
    let files = &lowered.files;
    let dcx = lowered.diag();
    let mut header_entries = diagnostics::locate(header_diagnostics, files, &lengths);
    normalize_entries(&mut header_entries, requested);
    let mut entries = diagnostics::locate(lowered.take_diagnostics(), files, &lengths);
    let _body = seal_metrics::Timer::start(seal_metrics::Stage::Body);
    let declarations =
        seal_typeck::check_declarations(hir, dcx, db.symbols().as_ref(), POINTER_WIDTH);
    entries.extend(diagnostics::locate(
        lowered.take_diagnostics(),
        files,
        &lengths,
    ));

    let owners: Vec<_> = hir
        .definitions()
        .iter_enumerated()
        .filter(|(definition, data)| {
            files.get(data.span.file()) == requested
                || (requested.is_synthetic()
                    && super::body_touches_file(hir, files, *definition, requested))
        })
        .map(|(definition, _)| definition)
        .collect();
    for owner in owners {
        salsa::Database::unwind_if_revision_cancelled(db);
        let Some(body) = hir.body_id_of(owner) else {
            continue;
        };
        // A closure's signature comes from its expected type at the creating
        // expression, so only the enclosing body checks it.
        if hir.body(body).kind == BodyKind::Closure {
            continue;
        }
        let _ = seal_typeck::check_body(
            hir,
            dcx,
            db.symbols().as_ref(),
            POINTER_WIDTH,
            &declarations,
            body,
        );
        entries.extend(diagnostics::locate(
            lowered.take_diagnostics(),
            files,
            &lengths,
        ));
    }

    normalize_entries(&mut entries, requested);
    let mut frontend_entries = header_entries.clone();
    frontend_entries.extend(entries.iter().cloned());
    normalize_entries(&mut frontend_entries, requested);
    BodyLowering {
        diagnostics: Arc::new(FileBodyDiagnostics {
            entries,
            complete: true,
        }),
        header: Arc::new(HeaderDiagnostics::from_entries(header_entries, true)),
        frontend: Arc::new(FileBodyDiagnostics {
            entries: frontend_entries,
            complete: true,
        }),
        expansions: Arc::new(lowered.expansions.body_for(requested)),
    }
}
