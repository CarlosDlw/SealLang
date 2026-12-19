//! Combined header and body diagnostics of one generated document.
//!
//! The query combines the header diagnostics of the expansion's package with
//! the body diagnostics of the synthetic input once per revision, so every
//! diagnostic consumer shares one computation and only the requested file's
//! entries are cloned.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
// The generated helper is not const-evaluated on the supported compiler.
#![allow(clippy::incompatible_msrv)]

use std::sync::Arc;

use crate::db::{Db, FileText, ProjectModel};
use crate::semantic::{file_body_lowering, project_facts};

/// Returns the header and body diagnostics of one generated document.
#[salsa::tracked]
pub(crate) fn expansion_diagnostics_query(
    db: &dyn Db,
    project: ProjectModel,
    input: FileText,
) -> Arc<Vec<crate::Diagnostic>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let file = *input.file(db);
    if !file.is_synthetic() {
        return Arc::new(Vec::new());
    }
    let results = project_facts(db, project);
    let Some(package) = results.expansions().package_of(file) else {
        return Arc::new(Vec::new());
    };
    let Some(facts) = results.get(package) else {
        return Arc::new(Vec::new());
    };
    if !facts.diagnostics.is_complete() {
        return Arc::new(Vec::new());
    }
    let lowered = file_body_lowering(db, project, input);
    if !lowered.diagnostics.is_complete() {
        return Arc::new(Vec::new());
    }
    let mut diagnostics = Vec::new();
    diagnostics.extend(facts.diagnostics.for_file(file).cloned());
    diagnostics.extend(lowered.diagnostics.for_file(file).cloned());
    Arc::new(diagnostics)
}
