//! Reusable syntax views of one revision.
//!
//! Completion asks for the same file's locals and declaration index once per
//! keystroke. Rebuilding them from the syntax tree on every request is
//! quadratic across a typing session, so the analysis host keeps one copy per
//! file and drops all of them when any text changes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use seal_ide_db::RootDatabase;
use seal_vfs::FileId;

use crate::hover::DeclarationIndex;
use crate::local_scopes::LocalScopes;

/// The per-revision syntax views shared by feature requests.
#[derive(Default)]
pub(crate) struct AnalysisCache {
    locals: Mutex<HashMap<FileId, Arc<LocalScopes>>>,
    declarations: Mutex<HashMap<FileId, Arc<DeclarationIndex>>>,
}

impl AnalysisCache {
    /// Returns the local scopes of `file`, building them on first use.
    ///
    /// A file without text answers `None`; a file the database does not have is
    /// not an error, because completion must answer on a partial project.
    pub(crate) fn locals(&self, db: &RootDatabase, file: FileId) -> Option<Arc<LocalScopes>> {
        if let Some(scopes) = lock(&self.locals).get(&file) {
            return Some(Arc::clone(scopes));
        }
        let scopes = Arc::new(LocalScopes::collect(db, file, &db.parse(file)?.ast));
        lock(&self.locals).insert(file, Arc::clone(&scopes));
        Some(scopes)
    }

    /// Returns the declaration index of `file`, building it on first use.
    pub(crate) fn declarations(
        &self,
        db: &RootDatabase,
        file: FileId,
    ) -> Option<Arc<DeclarationIndex>> {
        if let Some(index) = lock(&self.declarations).get(&file) {
            return Some(Arc::clone(index));
        }
        let index = Arc::new(DeclarationIndex::build(db, file)?);
        lock(&self.declarations).insert(file, Arc::clone(&index));
        Some(index)
    }

    /// Drops every cached view.
    pub(crate) fn clear(&self) {
        lock(&self.locals).clear();
        lock(&self.declarations).clear();
    }
}

/// Locks a cache map, recovering from a panicked writer.
///
/// The maps hold plain values, so a panic while holding the lock cannot leave
/// one in a broken state; recovering keeps the next request answering instead
/// of poisoning the whole host.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}
