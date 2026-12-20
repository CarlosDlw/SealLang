//! Body and type-checking diagnostics for one file.
//!
//! The per-file query composes the package's header state, declaration checks,
//! per-owner body results, and the file's body-phase validation. Each owner is
//! lowered and type-checked in its own query against the frozen package header,
//! so an edit to one owner backdates every other owner's result. The composition
//! resolves anchored diagnostics against the current file layouts and returns
//! both the header and body views used by diagnostic consumers.
//!
//! Synthetic files belong to the expansion that produced them. Their composition
//! collects the owner results whose touched file set includes the generated
//! document, so generated bodies and diagnostics stay position-independent too.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
// The generated helper is not const-evaluated on the supported compiler.
#![allow(clippy::incompatible_msrv)]

use std::collections::BTreeMap;
use std::sync::Arc;

use seal_vfs::FileId;

use super::ExpansionFiles;
use super::anchors::AnchorTable;
use super::diagnostics::{HeaderDiagnostics, LocatedDiagnostic};
use super::owner::{
    declaration_check_query, file_validation_query, owner_body_query, resolve_diagnostics,
};
use super::package::{
    PackageHeaderLowering, current_anchor_table, header_expansions_query,
    package_header_diagnostics_query, package_header_lowering_query,
};
use super::semantics::synthetic_matches;
use crate::db::Db;
use crate::project::Project;
use crate::workspace::WorkspaceInput;

/// The header diagnostics of one file, complete when the package lowered.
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BodyLowering {
    /// The declaration, body, and validation diagnostics of the file.
    pub(crate) diagnostics: Arc<FileBodyDiagnostics>,
    /// The header diagnostics located in the file.
    pub(crate) header: Arc<HeaderDiagnostics>,
    /// The header and body diagnostics merged for the file.
    pub(crate) frontend: Arc<FileBodyDiagnostics>,
    /// The body-phase documents produced by calls in the file.
    pub(crate) expansions: Arc<ExpansionFiles>,
}

impl BodyLowering {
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
pub(crate) fn normalize_entries(entries: &mut Vec<LocatedDiagnostic>, file: FileId) {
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

fn resolve_filtered(
    db: &dyn Db,
    workspace: WorkspaceInput,
    anchored: &[super::anchors::AnchoredDiagnostic],
    lengths: &BTreeMap<FileId, u32>,
    file: FileId,
) -> Vec<LocatedDiagnostic> {
    let mut entries = resolve_diagnostics(db, workspace, anchored, lengths);
    normalize_entries(&mut entries, file);
    entries
}

fn anchor_files_for(
    anchored_diagnostics: &[super::anchors::AnchoredDiagnostic],
    expansions: &super::expansions::AnchoredExpansions,
) -> Vec<FileId> {
    let mut files = Vec::new();
    for diagnostic in anchored_diagnostics {
        diagnostic.layout_files(&mut files);
    }
    expansions.layout_files(&mut files);
    files.sort_unstable();
    files.dedup();
    files
}

fn build_real(
    db: &dyn Db,
    workspace: WorkspaceInput,
    requested: FileId,
    package: usize,
    state: &PackageHeaderLowering,
) -> Option<BodyLowering> {
    seal_cancel::checkpoint();
    let header = package_header_diagnostics_query(db, workspace, package as u32)?;
    let declarations = declaration_check_query(db, workspace, package as u32)?;
    state.snapshot.as_ref()?;
    let validation = file_validation_query(db, workspace, package as u32, requested);

    let mut lengths = (*state.lengths).clone();
    let mut owners = Vec::new();
    for slot in state.owners.for_file(requested) {
        seal_cancel::checkpoint();
        let result = owner_body_query(db, workspace, package as u32, slot.file, slot.item)?;
        for (document, _) in result.expansions.entries() {
            lengths.insert(
                document.file,
                u32::try_from(document.text.len()).unwrap_or(u32::MAX),
            );
        }
        owners.push(result);
    }
    let mut anchor_files = anchor_files_for(&declarations.diagnostics, &Default::default());
    for result in &owners {
        anchor_files.extend(anchor_files_for(&result.diagnostics, &result.expansions));
    }
    anchor_files.extend(anchor_files_for(
        &validation.diagnostics,
        &Default::default(),
    ));
    anchor_files.sort_unstable();
    anchor_files.dedup();
    let table: AnchorTable = current_anchor_table(db, workspace, anchor_files, &lengths);

    let mut entries = resolve_diagnostics(db, workspace, &declarations.diagnostics, &lengths);
    normalize_entries(&mut entries, requested);
    for result in &owners {
        let mut owner_entries: Vec<LocatedDiagnostic> = result
            .diagnostics
            .iter()
            .filter_map(|diagnostic| diagnostic.resolve(&table))
            .collect();
        normalize_entries(&mut owner_entries, requested);
        entries.extend(owner_entries);
    }
    let mut validation_entries: Vec<LocatedDiagnostic> = validation
        .diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.resolve(&table))
        .collect();
    normalize_entries(&mut validation_entries, requested);
    entries.extend(validation_entries);
    normalize_entries(&mut entries, requested);

    let mut header_entries: Vec<LocatedDiagnostic> = header
        .entries()
        .iter()
        .filter(|entry| entry.file == requested)
        .cloned()
        .collect();
    normalize_entries(&mut header_entries, requested);

    let mut expanded = ExpansionFiles::default();
    for result in &owners {
        let resolved = result.expansions.resolve(&table);
        expanded.append(&resolved);
    }
    let expansions = expanded.body_for(requested);

    let mut frontend_entries = header_entries.clone();
    frontend_entries.extend(entries.iter().cloned());
    normalize_entries(&mut frontend_entries, requested);
    Some(BodyLowering {
        diagnostics: Arc::new(FileBodyDiagnostics {
            entries,
            complete: true,
        }),
        header: Arc::new(HeaderDiagnostics::from_entries(header_entries, true)),
        frontend: Arc::new(FileBodyDiagnostics {
            entries: frontend_entries,
            complete: true,
        }),
        expansions: Arc::new(expansions),
    })
}

pub(super) fn candidate_packages(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    requested: FileId,
) -> (Option<usize>, Vec<usize>) {
    let header = header_expansions_query(db, workspace);
    let header_package = header.for_file(requested).map(|document| document.package);
    let mut packages = Vec::new();
    if let Some(package) = header_package {
        packages.push(package);
    }
    if let Some(producer) = db.generated_producer(requested) {
        if let Some(package) = model.package_of_file(producer) {
            if !packages.contains(&package) {
                packages.push(package);
            }
        } else if let Some(document) = header.for_file(producer)
            && !packages.contains(&document.package)
        {
            packages.push(document.package);
        }
    }
    if packages.is_empty() {
        packages.extend(0..model.packages.len());
    }
    (header_package, packages)
}

fn build_synthetic(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    requested: FileId,
) -> Option<BodyLowering> {
    let (header_package, candidates) = candidate_packages(db, workspace, model, requested);
    let (_, matched) = synthetic_matches(db, workspace, model, requested);
    let mut header_diagnostics: Option<(usize, Arc<HeaderDiagnostics>)> = None;
    let mut declaration_diagnostics = Vec::new();
    let mut lengths = BTreeMap::new();
    let matched_packages: std::collections::BTreeSet<usize> =
        matched.iter().map(|(package, _, _)| *package).collect();

    for package in &candidates {
        seal_cancel::checkpoint();
        let Some(state) = package_header_lowering_query(db, workspace, *package as u32) else {
            continue;
        };
        if let Some(header_pkg) = header_package
            && header_pkg == *package
        {
            header_diagnostics = package_header_diagnostics_query(db, workspace, *package as u32)
                .map(|diagnostics| (*package, diagnostics));
            if let Some(declarations) = declaration_check_query(db, workspace, *package as u32) {
                declaration_diagnostics = declarations.diagnostics.clone();
            }
        }
        if matched_packages.contains(package) || header_package == Some(*package) {
            lengths.extend(state.lengths.iter().map(|(file, length)| (*file, *length)));
        }
    }
    for (_, _, result) in &matched {
        for (document, _) in result.expansions.entries() {
            lengths.insert(
                document.file,
                u32::try_from(document.text.len()).unwrap_or(u32::MAX),
            );
        }
    }
    if header_package.is_none() && matched.is_empty() {
        return None;
    }

    let mut anchor_files: Vec<FileId> = Vec::new();
    for (_, _, result) in &matched {
        anchor_files.extend(anchor_files_for(&result.diagnostics, &result.expansions));
    }
    anchor_files.extend(anchor_files_for(
        &declaration_diagnostics,
        &Default::default(),
    ));
    anchor_files.sort_unstable();
    anchor_files.dedup();
    let table = current_anchor_table(db, workspace, anchor_files, &lengths);

    let mut header_entries = Vec::new();
    if let Some((_, diagnostics)) = &header_diagnostics {
        header_entries.extend(
            diagnostics
                .entries()
                .iter()
                .filter(|entry| entry.file == requested)
                .cloned(),
        );
    }
    normalize_entries(&mut header_entries, requested);

    let mut entries =
        resolve_filtered(db, workspace, &declaration_diagnostics, &lengths, requested);
    for (_, _, result) in &matched {
        let mut owner_entries: Vec<LocatedDiagnostic> = result
            .diagnostics
            .iter()
            .filter_map(|diagnostic| diagnostic.resolve(&table))
            .collect();
        normalize_entries(&mut owner_entries, requested);
        entries.extend(owner_entries);
    }
    normalize_entries(&mut entries, requested);

    let mut expanded = ExpansionFiles::default();
    for (_, _, result) in &matched {
        let resolved = result.expansions.resolve(&table);
        expanded.append(&resolved);
    }
    let expansions = expanded.body_for(requested);

    let mut frontend_entries = header_entries.clone();
    frontend_entries.extend(entries.iter().cloned());
    normalize_entries(&mut frontend_entries, requested);
    Some(BodyLowering {
        diagnostics: Arc::new(FileBodyDiagnostics {
            entries,
            complete: true,
        }),
        header: Arc::new(HeaderDiagnostics::from_entries(header_entries, true)),
        frontend: Arc::new(FileBodyDiagnostics {
            entries: frontend_entries,
            complete: true,
        }),
        expansions: Arc::new(expansions),
    })
}

/// Computes the body diagnostics and the body-phase documents of `file`.
#[salsa::tracked]
pub(crate) fn file_body_lowering(
    db: &dyn Db,
    workspace: WorkspaceInput,
    requested: FileId,
) -> BodyLowering {
    salsa::Database::unwind_if_revision_cancelled(db);
    let Some(model) = workspace.project(db).as_deref() else {
        return BodyLowering::empty(false);
    };
    if !requested.is_synthetic() {
        let Some(package) = model.package_of_file(requested) else {
            return BodyLowering::empty(false);
        };
        let Some(state) = package_header_lowering_query(db, workspace, package as u32) else {
            return BodyLowering::empty(false);
        };
        build_real(db, workspace, requested, package, &state)
            .unwrap_or_else(|| BodyLowering::empty(false))
    } else {
        build_synthetic(db, workspace, model, requested)
            .unwrap_or_else(|| BodyLowering::empty(false))
    }
}
