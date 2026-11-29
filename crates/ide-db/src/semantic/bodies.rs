//! Body and type-checking diagnostics for one file.
//!
//! The query lowers the package, discards the header diagnostics (the header
//! query already owns them), builds the declaration table once, and type-checks
//! only the bodies whose owner span belongs to the requested file. The whole
//! package is lowered because the type checker reads signatures from lowered
//! bodies; the item tree removes that interim cost. A closure belongs to the
//! expression that creates it, so only the enclosing body checks it. Every other
//! owner is checked on its own, including a local static and a const
//! initializer.
//!
//! Body values keep absolute spans. A body result is valid only for the
//! revision that produced it; nothing is remapped or reused after an edit moves
//! the text. The package-wide lowering is the same granule the header facts use,
//! and the performance gate decides whether it needs the item-tree work later.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
// The generated helper is not const-evaluated on the supported compiler.
#![allow(clippy::incompatible_msrv)]

use std::sync::Arc;

use seal_diagnostics::DiagCtxt;
use seal_hir::{BodyKind, lower_package_headers};
use seal_span::SourceMap;
use seal_ty::CAbiProperties;
use seal_vfs::FileId;

use super::diagnostics::{self, LocatedDiagnostic};
use super::{Prepared, prepare};
use crate::compiler::Recording;
use crate::db::{Db, FileText, ProjectModel, span_file};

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

/// Computes the body diagnostics of the file behind `file`.
#[salsa::tracked]
pub(crate) fn file_body_diagnostics(
    db: &dyn Db,
    project: ProjectModel,
    file: FileText,
) -> FileBodyDiagnostics {
    let model = project.model(db);
    let requested_span = *file.span_file(db);
    let Some(file_id) = model
        .packages
        .iter()
        .flat_map(|package| package.files.iter())
        .map(|entry| entry.file)
        .find(|file| span_file(*file) == requested_span)
    else {
        return FileBodyDiagnostics::empty(false);
    };
    if model.package_of_file(file_id).is_none() {
        return FileBodyDiagnostics::empty(false);
    }
    let Some(prepared) = prepare(db, model) else {
        return FileBodyDiagnostics::empty(false);
    };
    let Prepared {
        plan,
        asts,
        lengths,
        files,
        ..
    } = prepared;

    let recorder = Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let headers = lower_package_headers(
        &plan,
        &asts,
        &dcx,
        db.symbols().as_ref(),
        CAbiProperties::default(),
    );
    // The header query is the single owner of these diagnostics.
    let _ = recorder.take();
    // Signatures are built from body metadata, which the type checker reads
    // from the tree. Finish the body phase so the declaration pass has every
    // signature; only the requested file's bodies are type-checked below.
    let hir = headers.finish();
    let mut entries = diagnostics::locate(recorder.take(), &files, &lengths);

    let declarations =
        seal_typeck::check_declarations(&hir, &dcx, db.symbols().as_ref(), POINTER_WIDTH);
    entries.extend(diagnostics::locate(recorder.take(), &files, &lengths));

    let owners: Vec<_> = hir
        .definitions()
        .iter_enumerated()
        .filter(|(_, data)| files.get(data.span.file()) == file_id)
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
            &hir,
            &dcx,
            db.symbols().as_ref(),
            POINTER_WIDTH,
            &declarations,
            body,
        );
        entries.extend(diagnostics::locate(recorder.take(), &files, &lengths));
    }

    entries.retain(|entry| entry.file == file_id);
    entries.sort_by(|left, right| {
        left.diagnostic
            .range
            .start
            .cmp(&right.diagnostic.range.start)
            .then_with(|| left.diagnostic.range.end.cmp(&right.diagnostic.range.end))
            .then_with(|| left.diagnostic.code.cmp(&right.diagnostic.code))
            .then_with(|| left.diagnostic.message.cmp(&right.diagnostic.message))
            .then_with(|| left.diagnostic.severity.cmp(&right.diagnostic.severity))
    });
    entries.dedup_by(|left, right| {
        left.file == right.file
            && left.diagnostic.range == right.diagnostic.range
            && left.diagnostic.code == right.diagnostic.code
            && left.diagnostic.message == right.diagnostic.message
            && left.diagnostic.severity == right.diagnostic.severity
    });
    FileBodyDiagnostics {
        entries,
        complete: true,
    }
}
