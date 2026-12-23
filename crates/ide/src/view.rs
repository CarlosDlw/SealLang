//! Per-view analysis slots and worker-side snapshot acquisition.
//!
//! The host never holds a database lock while the main loop applies edits or
//! replaces the workspace. Each view owns a slot with its own database lock and
//! pending input queue. The main loop only appends changed texts to those
//! queues; a worker drains the queue and clones a Salsa snapshot inside the
//! slot lock, then runs every query outside it.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;

use seal_ide_db::{FileData, Project, RootDatabase, workspace_files_from_vfs};
use seal_symbol::Interner;
use seal_vfs::{FileId, Vfs};
use seal_workspace::Workspace;

use crate::cache::AnalysisCache;
use crate::{Analysis, AnalysisStamp};

/// One batch of effective file texts recorded for a host revision.
#[derive(Clone)]
struct PendingBatch {
    revision: u64,
    changes: Vec<(FileId, Option<Arc<str>>)>,
}

#[derive(Default)]
struct ViewState {
    db: Option<RootDatabase>,
    applied_revision: u64,
}

/// One installed view's database lock, pending inputs, and generation.
pub(crate) struct ViewSlot {
    model: Option<Project>,
    generation: AtomicU64,
    loaded: AtomicBool,
    release_pending: AtomicBool,
    last_used: AtomicU64,
    pending: Mutex<VecDeque<PendingBatch>>,
    state: Mutex<ViewState>,
    generated: Mutex<BTreeSet<FileId>>,
}

impl ViewSlot {
    /// Creates a slot, optionally with an already materialized base database.
    pub(crate) fn new(
        model: Option<Project>,
        db: Option<RootDatabase>,
        applied_revision: u64,
        generation: u64,
    ) -> Self {
        let loaded = db.is_some();
        Self {
            model,
            generation: AtomicU64::new(generation),
            loaded: AtomicBool::new(loaded),
            release_pending: AtomicBool::new(false),
            last_used: AtomicU64::new(0),
            pending: Mutex::new(VecDeque::new()),
            state: Mutex::new(ViewState {
                db,
                applied_revision,
            }),
            generated: Mutex::new(BTreeSet::new()),
        }
    }

    /// Records one logical batch for workers to apply later.
    pub(crate) fn enqueue(&self, revision: u64, changes: &[(FileId, Option<Arc<str>>)]) {
        let mut pending = lock(&self.pending);
        pending.push_back(PendingBatch {
            revision,
            changes: changes.to_vec(),
        });
    }

    /// Returns the slot's current generation.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Returns whether the database is currently materialized.
    pub(crate) fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }

    /// Records that this slot was requested at the given use sequence.
    pub(crate) fn touch(&self, sequence: u64) {
        self.last_used.store(sequence, Ordering::Release);
    }

    /// Returns the last use sequence of this slot.
    pub(crate) fn last_used(&self) -> u64 {
        self.last_used.load(Ordering::Acquire)
    }

    /// Returns whether this slot produced the generated document `file`.
    pub(crate) fn owns_generated(&self, file: FileId) -> bool {
        lock(&self.generated).contains(&file)
    }

    /// Records generated documents the server handed out from this view.
    pub(crate) fn register_generated(&self, files: impl IntoIterator<Item = FileId>) {
        lock(&self.generated).extend(files);
    }

    /// Releases the database without blocking on a busy view.
    ///
    /// The generation advances immediately so snapshots from the old database
    /// fail the freshness gate. If a worker holds the database lock, the drop
    /// runs at the next snapshot boundary.
    pub(crate) fn release(&self) -> bool {
        if !self.loaded.swap(false, Ordering::AcqRel) {
            return false;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.release_pending.store(true, Ordering::Release);
        lock(&self.generated).clear();
        if let Ok(mut state) = self.state.try_lock() {
            state.db = None;
            state.applied_revision = 0;
            self.release_pending.store(false, Ordering::Release);
        }
        true
    }

    /// Returns the semantic-cache statistics without blocking on a busy view.
    pub(crate) fn cache_stats(&self) -> seal_ide_db::SemanticCacheStats {
        self.state
            .try_lock()
            .ok()
            .and_then(|state| state.db.as_ref().map(RootDatabase::semantic_cache_stats))
            .unwrap_or_default()
    }

    /// Holds the view database lock open to model a busy worker in tests.
    #[cfg(test)]
    pub(crate) fn block_for_test(&self) -> SlotBlocker<'_> {
        SlotBlocker {
            _guard: lock(&self.state),
        }
    }

    /// Drains pending batches up to `up_to`, keeping newer ones for later.
    fn take_pending_until(&self, up_to: u64) -> Vec<PendingBatch> {
        let mut pending = lock(&self.pending);
        let mut taken = Vec::new();
        while pending.front().is_some_and(|batch| batch.revision <= up_to) {
            if let Some(batch) = pending.pop_front() {
                taken.push(batch);
            }
        }
        taken
    }

    /// Discards pending batches already represented in a fresh database.
    fn discard_pending_until(&self, up_to: u64) {
        let mut pending = lock(&self.pending);
        while pending.front().is_some_and(|batch| batch.revision <= up_to) {
            pending.pop_front();
        }
    }

    /// Catches up and captures one immutable snapshot of this view.
    pub(crate) fn snapshot(&self, handle: &SnapshotHandle) -> Analysis {
        let lock_started = Instant::now();
        let mut state = lock(&self.state);
        seal_metrics::record_stage(seal_metrics::Stage::LockWait, lock_started.elapsed());
        let _snapshot = seal_metrics::Timer::start(seal_metrics::Stage::Snapshot);
        if self.release_pending.swap(false, Ordering::AcqRel) {
            state.db = None;
            state.applied_revision = 0;
            lock(&self.generated).clear();
        }
        let detached = handle.stamp.view_generation != self.generation();
        if detached {
            let snapshot = create_database(self.model.as_ref(), &handle.vfs, &handle.shared)
                .with_expansion_scope(handle.body)
                .with_generated_producers(Some(Arc::clone(&handle.generated_producers)));
            if self.release_pending.swap(false, Ordering::AcqRel) {
                state.db = None;
                state.applied_revision = 0;
                lock(&self.generated).clear();
            }
            return Analysis::new(
                snapshot,
                Arc::clone(&handle.vfs),
                Arc::clone(&handle.workspace),
                Arc::clone(&handle.cache),
                handle.stamp,
            );
        }
        let target = handle.stamp.revision;
        if state.db.is_none() {
            self.discard_pending_until(target);
            state.db = Some(create_database(
                self.model.as_ref(),
                &handle.vfs,
                &handle.shared,
            ));
            state.applied_revision = target;
            self.loaded.store(true, Ordering::Release);
        } else if state.applied_revision < target {
            let batches = self.take_pending_until(target);
            let mut applied = state.applied_revision;
            if let Some(db) = state.db.as_mut() {
                for batch in batches {
                    if batch.revision <= applied {
                        continue;
                    }
                    apply_batch(db, &batch.changes);
                    applied = batch.revision;
                }
            }
            state.applied_revision = applied;
        }
        let db = state
            .db
            .as_mut()
            .expect("a materialized view has a database");
        let snapshot = db
            .clone()
            .with_expansion_scope(handle.body)
            .with_generated_producers(Some(Arc::clone(&handle.generated_producers)));
        if self.release_pending.swap(false, Ordering::AcqRel) {
            state.db = None;
            state.applied_revision = 0;
            lock(&self.generated).clear();
        }
        Analysis::new(
            snapshot,
            Arc::clone(&handle.vfs),
            Arc::clone(&handle.workspace),
            Arc::clone(&handle.cache),
            handle.stamp,
        )
    }
}

/// A lightweight request for a snapshot of one view.
///
/// Creating a handle takes no database lock. A worker calls
/// [`SnapshotHandle::snapshot`] to apply pending inputs and capture the
/// snapshot at the revision the handle names.
#[derive(Clone)]
pub struct SnapshotHandle {
    slot: Arc<ViewSlot>,
    stamp: AnalysisStamp,
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    cache: Arc<AnalysisCache>,
    body: Option<FileId>,
    generated_producers: Arc<HashMap<FileId, FileId>>,
    shared: Arc<SharedInputs>,
}

/// The immutable host state a snapshot handle carries.
pub(crate) struct SnapshotInputs {
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    cache: Arc<AnalysisCache>,
    generated_producers: Arc<HashMap<FileId, FileId>>,
    shared: Arc<SharedInputs>,
}

impl SnapshotInputs {
    /// Bundles the shared host state for one snapshot handle.
    pub(crate) fn new(
        vfs: Arc<Vfs>,
        workspace: Arc<Workspace>,
        cache: Arc<AnalysisCache>,
        generated_producers: Arc<HashMap<FileId, FileId>>,
        shared: Arc<SharedInputs>,
    ) -> Self {
        Self {
            vfs,
            workspace,
            cache,
            generated_producers,
            shared,
        }
    }
}

impl SnapshotHandle {
    /// Creates a handle for one view and revision.
    pub(crate) fn new(
        slot: Arc<ViewSlot>,
        stamp: AnalysisStamp,
        body: Option<FileId>,
        inputs: SnapshotInputs,
    ) -> Self {
        Self {
            slot,
            stamp,
            vfs: inputs.vfs,
            workspace: inputs.workspace,
            cache: inputs.cache,
            body,
            generated_producers: inputs.generated_producers,
            shared: inputs.shared,
        }
    }

    /// Returns the stamp this handle captures.
    pub fn stamp(&self) -> AnalysisStamp {
        self.stamp
    }

    /// Returns the view this handle answers for.
    pub fn view(&self) -> usize {
        self.stamp.view
    }

    /// Returns the VFS snapshot this handle captures.
    pub fn vfs(&self) -> &Arc<Vfs> {
        &self.vfs
    }

    /// Catches up the view and captures the immutable snapshot.
    pub fn snapshot(&self) -> Analysis {
        self.slot.snapshot(self)
    }
}

/// Keeps one view's database lock held for the duration of a test.
#[cfg(test)]
pub(crate) struct SlotBlocker<'a> {
    _guard: MutexGuard<'a, ViewState>,
}

fn apply_batch(db: &mut RootDatabase, changes: &[(FileId, Option<Arc<str>>)]) {
    let _ = db.apply_file_batch(changes);
}

/// Builds one view's database from its model and the effective texts.
/// The immutable inputs and interner shared by every view of one host.
///
/// A view materialized from a VFS snapshot receives the same file table and
/// symbol interner already used by the base view; materialization installs
/// only the view's project model. The table cache is keyed by the VFS snapshot
/// identity, so edits naturally invalidate it without copying on apply.
type WorkspaceTable = Arc<BTreeMap<FileId, FileData>>;
type TableCache = Option<(Weak<Vfs>, WorkspaceTable)>;

pub(crate) struct SharedInputs {
    symbols: Arc<Interner>,
    tables: Mutex<TableCache>,
}

impl SharedInputs {
    /// Creates an empty shared-input context with one symbol table.
    pub(crate) fn new() -> Self {
        Self {
            symbols: Arc::new(Interner::new()),
            tables: Mutex::new(None),
        }
    }

    /// Releases the cached table after a VFS or revision change.
    pub(crate) fn invalidate(&self) {
        lock(&self.tables).take();
    }

    /// Returns the immutable file table for one VFS snapshot.
    fn files(&self, vfs: &Arc<Vfs>) -> WorkspaceTable {
        let mut tables = lock(&self.tables);
        if let Some((cached, files)) = &*tables
            && cached
                .upgrade()
                .is_some_and(|cached| Arc::ptr_eq(&cached, vfs))
        {
            return Arc::clone(files);
        }
        let files = workspace_files_from_vfs(vfs);
        *tables = Some((Arc::downgrade(vfs), Arc::clone(&files)));
        files
    }
}

/// Builds a view database over the shared workspace inputs.
pub(crate) fn create_database(
    project: Option<&Project>,
    vfs: &Arc<Vfs>,
    shared: &SharedInputs,
) -> RootDatabase {
    let files = shared.files(vfs);
    let fallback = Arc::clone(&files);
    let symbols = Arc::clone(&shared.symbols);
    match RootDatabase::from_shared_workspace(project.cloned().map(Arc::new), files, symbols) {
        Ok(db) => db,
        Err(error) => {
            // The model was validated when the host installed it, so a failure
            // here is a programming error; the view still answers syntax-only
            // requests instead of taking the server down.
            debug_assert!(false, "a validated view must install: {error:?}");
            RootDatabase::from_shared_workspace(None, fallback, Arc::clone(&shared.symbols))
                .expect("a database without a model cannot fail validation")
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}
