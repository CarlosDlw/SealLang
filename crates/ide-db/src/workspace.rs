//! The workspace input and the queries derived from it.
//!
//! One immutable Salsa input carries the effective real-file table and the
//! project model. Each logical batch updates it once. A tracked query derives
//! one file's text and span metadata and backdates when the text is unchanged,
//! so editing one file does not reparse another. Generated documents are query
//! outputs of the macro lowerings; they are never written as inputs.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
// The generated helper is not const-evaluated on the supported compiler.
#![allow(clippy::incompatible_msrv)]

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use seal_hash::stable_hash_of;
use seal_span::FileId as SpanFile;
use seal_vfs::{FileId, Vfs};

use crate::Parse;
use crate::compiler;
use crate::db::{Db, span_file};
use crate::semantic::{ExpansionFile, ExpansionFiles, file_body_lowering, header_expansions_query};

/// The effective text and identity of one analysis file.
///
/// Real files come from the workspace input. Generated files are produced by
/// the lowering queries and resolved through their expansion document.
#[derive(Clone, Debug)]
pub struct FileData {
    /// The VFS identity of the file.
    pub file: FileId,
    /// The span-space identity of the file.
    pub span_file: SpanFile,
    /// The effective text of the file.
    pub text: Arc<str>,
    /// Stable content fingerprint of the text.
    pub fingerprint: u128,
}

impl FileData {
    /// Builds the data of a real file from its text.
    pub(crate) fn from_text(file: FileId, text: Arc<str>) -> Self {
        let fingerprint = stable_hash_of(text.as_ref()).as_u128();
        Self {
            file,
            span_file: span_file(file),
            text,
            fingerprint,
        }
    }

    /// Builds the data of a generated document from its expansion.
    pub(crate) fn from_expansion(expansion: &ExpansionFile) -> Self {
        let fingerprint = stable_hash_of(expansion.text.as_ref()).as_u128();
        Self {
            file: expansion.file,
            span_file: expansion.span_file,
            text: Arc::clone(&expansion.text),
            fingerprint,
        }
    }
}

impl PartialEq for FileData {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
            && self.span_file == other.span_file
            && (Arc::ptr_eq(&self.text, &other.text) || self.text == other.text)
    }
}

impl Eq for FileData {}

/// Builds the immutable workspace file table of one VFS snapshot.
///
/// Multiple views materialized from the same snapshot share this table by
/// pointer; no view copies the file inputs. Every loaded effective text is
/// included, so the table does not depend on which project model reads it.
pub fn workspace_files_from_vfs(vfs: &Vfs) -> Arc<BTreeMap<FileId, FileData>> {
    let mut table = BTreeMap::new();
    for (file, text) in vfs.loaded_files() {
        table.insert(file, FileData::from_text(file, Arc::clone(text)));
    }
    Arc::new(table)
}

#[allow(missing_docs)]
pub(crate) mod input {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use seal_vfs::FileId;

    use super::FileData;
    use crate::project::Project;

    /// The immutable workspace state one database revision observes.
    ///
    /// The file table and the project model are separate fields so a text batch
    /// does not invalidate a query that only reads the model and vice versa.
    #[salsa::input]
    pub struct WorkspaceInput {
        /// Effective real-file texts keyed by VFS identity.
        #[returns(ref)]
        pub files: Arc<BTreeMap<FileId, FileData>>,
        /// The project model the analysis lowers, when one is installed.
        #[returns(ref)]
        pub project: Option<Arc<Project>>,
    }
}

pub(crate) use input::WorkspaceInput;

/// Resolves one file's text and identity.
///
/// A real file is read from the workspace table. A generated file is resolved
/// from the expansion tables of the lowerings that can produce it; no mutable
/// input exists for generated documents.
#[salsa::tracked(returns(clone))]
pub(crate) fn file_data_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<FileData> {
    if let Some(data) = workspace.files(db).get(&file) {
        return Some(data.clone());
    }
    if !file.is_synthetic() {
        return None;
    }
    let expansions = generated_expansion_query(db, workspace, file)?;
    let expansion = expansions.for_file(file)?;
    Some(FileData::from_expansion(expansion))
}

/// Finds the expansion table that produced one generated file.
///
/// Header documents are already in [`project_facts`]. Body documents come
/// from the per-file body lowering of the file that holds the call, which can
/// itself be a generated document. The search follows only files that contain
/// a macro marker, so a macro-free file is never lowered for this lookup.
#[salsa::tracked(returns(clone))]
pub(crate) fn generated_expansion_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<Arc<ExpansionFiles>> {
    let header = header_expansions_query(db, workspace);
    if header.for_file(file).is_some() {
        return Some(header);
    }
    if let Some(producer) = db.generated_producer(file) {
        let lowered = file_body_lowering(db, workspace, producer);
        if lowered.expansions.for_file(file).is_some() {
            return Some(Arc::clone(&lowered.expansions));
        }
    }
    let model = workspace.project(db).as_deref()?;
    let mut queue = VecDeque::new();
    let mut queued = HashSet::new();
    for expansion in header.files() {
        if expansion.text.contains('!') && queued.insert(expansion.file) {
            queue.push_back(expansion.file);
        }
    }
    let header_callers: HashSet<FileId> = header
        .files()
        .iter()
        .filter(|expansion| expansion.text.contains('!'))
        .filter_map(|expansion| expansion.call_site.map(|site| site.file))
        .collect();
    for package in &model.packages {
        for entry in &package.files {
            if queued.contains(&entry.file) {
                continue;
            }
            if file_may_expand_query(db, workspace, entry.file)
                || header_callers.contains(&entry.file)
            {
                queued.insert(entry.file);
                queue.push_back(entry.file);
            }
        }
    }
    while let Some(caller) = queue.pop_front() {
        if caller == file {
            continue;
        }
        let lowered = file_body_lowering(db, workspace, caller);
        if lowered.expansions.for_file(file).is_some() {
            return Some(Arc::clone(&lowered.expansions));
        }
        for expansion in lowered.expansions.files() {
            if expansion.text.contains('!') && queued.insert(expansion.file) {
                queue.push_back(expansion.file);
            }
        }
    }
    None
}

/// Reports whether one file's text can invoke a macro, cached per file.
///
/// The query flows through [`file_data_query`], whose equality backdates when
/// the text is unchanged, so editing another file leaves this answer cached
/// and does not invalidate the synthetic expansion lookup.
#[salsa::tracked(returns(clone))]
fn file_may_expand_query(db: &dyn Db, workspace: WorkspaceInput, file: FileId) -> bool {
    file_data_query(db, workspace, file).is_some_and(|data| data.text.contains('!'))
}

/// Returns the expansion table for one request scope.
///
/// The header documents are always present. When the request names `body`, the
/// body documents produced by that file are appended, and for a generated file
/// the table that produced it is appended first so its provenance resolves.
#[salsa::tracked(returns(clone))]
pub(crate) fn expansion_scope_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    body: Option<FileId>,
) -> Arc<ExpansionFiles> {
    let header = header_expansions_query(db, workspace);
    let Some(body) = body else {
        return header;
    };
    let mut merged = (*header).clone();
    if body.is_synthetic()
        && let Some(producer) = generated_expansion_query(db, workspace, body)
    {
        merged.append(&producer);
    }
    let lowered = file_body_lowering(db, workspace, body);
    merged.append(&lowered.expansions);
    Arc::new(merged)
}

/// Parses one file, or returns `None` when the database has no such file.
///
/// The query depends on [`file_data_query`], whose equality backdates when the
/// file's text is unchanged, so an edit to another file does not re-parse this
/// one.
#[salsa::tracked(no_eq, returns(clone))]
pub(crate) fn parse_file(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<Arc<Parse>> {
    let _stage = seal_metrics::Timer::start(seal_metrics::Stage::Parse);
    salsa::Database::unwind_if_revision_cancelled(db);
    let data = file_data_query(db, workspace, file)?;
    Some(compiler::parse_text(
        data.file,
        data.span_file,
        &data.text,
        Arc::clone(db.symbols()),
    ))
}

#[cfg(test)]
mod tests;
