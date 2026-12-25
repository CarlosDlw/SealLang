use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_ide_db::{Project, ProjectError};
use seal_vfs::{FileId, Vfs, VfsChange};
use seal_workspace::{RootState, Workspace};

use crate::cache::AnalysisCache;
use crate::view::{SharedInputs, SnapshotHandle, SnapshotInputs, ViewSlot, create_database};
use crate::{Analysis, AnalysisStamp};

/// The mutable world owned by the server's main loop.
///
/// The host is the only writer. It applies VFS changes to the analysis
/// database, replaces the workspace model, and hands out [`Analysis`] snapshots
/// to workers. Applying a change is cheap: text is spliced by the VFS before it
/// arrives here, and no query runs at apply time.
///
/// Each analysis view has its own database. The base view is the editor's view
/// of the packages; every test or benchmark target that needs a different
/// configuration has one more view. A request is answered by the database that
/// contains its file, so two targets may compile the same helper file without
/// sharing a package.
///
/// A view database is created on the first request that needs it and can be
/// released when the view is idle. A workspace with many test targets keeps one
/// cheap model per view and only pays for the analysis a request reads, so the
/// memory a workspace costs follows the views in use, not the number of targets
/// it declares. The base view is never released: it answers for files outside
/// every target and is the editor's default.
pub struct AnalysisHost {
    /// One isolated slot per installed view, base first.
    ///
    /// The host metadata is mutated only by the main loop. A slot owns its
    /// database lock, pending input queue, and generation, so workers catch up
    /// and query without holding any host-wide lock.
    slots: Vec<Arc<ViewSlot>>,
    /// The installed views, base first. Their models are cheap: they describe
    /// packages and files, not analysis results.
    models: Vec<Project>,
    file_views: HashMap<FileId, usize>,
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    cache: Arc<AnalysisCache>,
    /// The generation of the installed project model.
    project_generation: u64,
    revision: u64,
    /// The caller file that produced each server-registered generated document.
    generated_producers: Arc<HashMap<FileId, FileId>>,
    /// Immutable workspace file tables and symbol interner shared by views.
    shared: Arc<SharedInputs>,
    /// Monotonic sequence for least-recently-used view retention.
    use_clock: AtomicU64,
}

impl AnalysisHost {
    /// Creates a host over an existing snapshot and workspace.
    pub fn new(vfs: Arc<Vfs>, workspace: Workspace) -> Self {
        let shared = Arc::new(SharedInputs::new());
        let database = create_database(None, &vfs, &shared);
        Self {
            slots: vec![Arc::new(ViewSlot::new(None, Some(database), 0, 0))],
            models: Vec::new(),
            file_views: HashMap::new(),
            vfs,
            workspace: Arc::new(workspace),
            cache: Arc::new(AnalysisCache::default()),
            project_generation: 0,
            revision: 0,
            generated_producers: Arc::new(HashMap::new()),
            shared,
            use_clock: AtomicU64::new(0),
        }
    }

    /// Returns the current VFS snapshot.
    pub fn vfs(&self) -> &Arc<Vfs> {
        &self.vfs
    }

    /// Returns the current workspace model.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Returns the installed project model, when one exists.
    ///
    /// The server reads it to decide whether a file is already part of the
    /// analysis; a file outside the model is still analyzable on its own, but
    /// package-wide features answer nothing for it.
    pub fn project(&self) -> Option<&Project> {
        self.models.first()
    }

    /// Returns every installed analysis view, base first.
    pub fn projects(&self) -> impl Iterator<Item = &Project> {
        self.models.iter()
    }

    /// Returns the view that answers requests for `file`.
    ///
    /// The base view wins for a file it contains; otherwise the first view
    /// that names the file answers. A file outside every view still parses
    /// through the base database, but package-wide features answer nothing.
    pub fn snapshot_for(&self, file: FileId) -> Analysis {
        self.snapshot_handle(file).snapshot()
    }

    /// Returns a lightweight handle that a worker turns into a snapshot.
    ///
    /// The handle captures the current revision, project generation, view
    /// generation, VFS, and workspace without locking any view database. The
    /// worker catches up the view only up to the captured revision.
    pub fn snapshot_handle(&self, file: FileId) -> SnapshotHandle {
        self.view_handle(self.view_of(file), Some(file))
    }

    /// Returns a lightweight handle for the whole view.
    pub fn snapshot_view_handle(&self, view: usize) -> SnapshotHandle {
        self.view_handle(view, None)
    }

    fn view_handle(&self, view: usize, body: Option<FileId>) -> SnapshotHandle {
        let index = view.min(self.slots.len().saturating_sub(1));
        let slot = Arc::clone(&self.slots[index]);
        let sequence = self.use_clock.fetch_add(1, Ordering::Relaxed) + 1;
        slot.touch(sequence);
        let stamp = AnalysisStamp {
            revision: self.revision,
            project_generation: self.project_generation,
            view_generation: slot.generation(),
            view: index,
        };
        SnapshotHandle::new(
            slot,
            stamp,
            body,
            SnapshotInputs::new(
                Arc::clone(&self.vfs),
                Arc::clone(&self.workspace),
                Arc::clone(&self.cache),
                Arc::clone(&self.generated_producers),
                Arc::clone(&self.shared),
            ),
        )
    }

    /// Returns the index of the view that answers requests for `file`.
    pub fn view_of(&self, file: FileId) -> usize {
        self.view_containing(file).unwrap_or(0)
    }

    /// Returns the view that defines `file`, or `None` for a file no view owns.
    ///
    /// A generated document is not named by any model: it belongs to the view
    /// whose lowering produced it, which is only known from the view's
    /// database. The search covers the materialized views, in order. The
    /// language server keeps the view a generated document came from, so a
    /// multi-view workspace never has to guess from the host.
    pub fn view_containing(&self, file: FileId) -> Option<usize> {
        if let Some(view) = self.file_views.get(&file) {
            return Some(*view);
        }
        if !file.is_synthetic() {
            return None;
        }
        self.slots
            .iter()
            .enumerate()
            .find_map(|(view, slot)| slot.owns_generated(file).then_some(view))
    }

    /// Returns the number of installed views.
    pub fn view_count(&self) -> usize {
        self.models.len().max(1)
    }

    /// Returns whether a view's database is currently materialized.
    pub fn view_loaded(&self, view: usize) -> bool {
        self.slots.get(view).is_some_and(|slot| slot.is_loaded())
    }

    /// Returns the loaded views ordered from least to most recently used.
    ///
    /// A request touches its target view when the host creates the snapshot
    /// handle. The server uses this order to evict an idle target view when
    /// too many views are materialized at the same time.
    pub fn loaded_views_by_recency(&self) -> Vec<usize> {
        let mut views: Vec<(u64, usize)> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_loaded())
            .map(|(view, slot)| (slot.last_used(), view))
            .collect();
        views.sort_unstable_by_key(|(used, view)| (*used, *view));
        views.into_iter().map(|(_, view)| view).collect()
    }

    /// Releases a view's database, keeping its model.
    ///
    /// The analysis results are dropped and the next request materializes the
    /// view again from the VFS. The base view cannot be released, and releasing
    /// a view that is already idle is a no-op. Returns whether a database was
    /// dropped.
    pub fn release_view(&mut self, view: usize) -> bool {
        if view == 0 {
            return false;
        }
        self.slots.get(view).is_some_and(|slot| slot.release())
    }

    /// Returns the files one view names, in model order.
    pub fn files_of_view(&self, view: usize) -> Vec<FileId> {
        self.models.get(view).map_or_else(Vec::new, |project| {
            project
                .packages
                .iter()
                .flat_map(|package| package.files.iter().map(|file| file.file))
                .collect()
        })
    }

    /// Captures a snapshot of one view, materializing it when it is idle.
    ///
    /// This synchronous helper is a thin wrapper over the worker-side path:
    /// the view catches up its pending inputs and then clones a Salsa snapshot.
    pub fn snapshot_view(&self, view: usize) -> Analysis {
        self.snapshot_view_handle(view).snapshot()
    }

    /// Returns the stamp of `view` at the current revision and generations.
    pub fn analysis_stamp(&self, view: usize) -> AnalysisStamp {
        let index = view.min(self.slots.len().saturating_sub(1));
        let view_generation = self.slots[index].generation();
        AnalysisStamp {
            revision: self.revision,
            project_generation: self.project_generation,
            view_generation,
            view: index,
        }
    }

    /// Returns the size and hit count of the base view's semantic cache.
    pub fn semantic_cache_stats(&self) -> seal_ide_db::SemanticCacheStats {
        self.slots
            .first()
            .map_or_else(seal_ide_db::SemanticCacheStats::default, |slot| {
                slot.cache_stats()
            })
    }

    /// Records generated documents that requests may address from `view`.
    pub fn register_generated(&mut self, view: usize, files: impl IntoIterator<Item = FileId>) {
        if let Some(slot) = self.slots.get(view) {
            slot.register_generated(files);
        }
    }

    /// Records the caller file that produced one generated document.
    pub fn register_generated_producer(&mut self, file: FileId, producer: FileId) {
        Arc::make_mut(&mut self.generated_producers).insert(file, producer);
    }

    /// Returns every file the installed views name.
    pub fn project_files(&self) -> BTreeSet<FileId> {
        let mut files = BTreeSet::new();
        for project in self.projects() {
            for package in &project.packages {
                files.extend(package.files.iter().map(|file| file.file));
            }
        }
        files
    }

    /// Returns the current analysis revision.
    ///
    /// A revision is one write transaction: a document edit, a watcher batch, a
    /// workspace change, or any combination applied together.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the analysis-relevant text changes of one VFS batch.
    fn text_changes(&self, change: &VfsChange) -> Vec<(FileId, Option<Arc<str>>)> {
        let mut changes: Vec<(FileId, Option<Arc<str>>)> = Vec::new();
        for file in &change.changed {
            if !file.text_changed {
                continue;
            }
            let relevant = file.text.is_some()
                || self.file_views.contains_key(&file.id)
                || self.vfs.is_open(file.id)
                || change.vfs.is_open(file.id);
            if relevant {
                changes.push((file.id, file.text.clone()));
            }
        }
        changes
    }

    /// Applies a batch of file changes to the VFS and the analysis database.
    ///
    /// The revision advances only when analysis-relevant text changed. A save
    /// with identical content, a disk event for an open document, and a file
    /// state change without text do not create a revision.
    pub fn apply_vfs_change(&mut self, change: &VfsChange) {
        let changes = self.text_changes(change);
        if !Arc::ptr_eq(&self.vfs, &change.vfs) {
            self.shared.invalidate();
        }
        self.vfs = Arc::clone(&change.vfs);
        if changes.is_empty() {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        for slot in &self.slots {
            slot.enqueue(revision, &changes);
        }
    }

    /// Installs a VFS batch and a project model as one logical revision.
    ///
    /// The models are validated before any state changes, so a rejected model
    /// leaves the previous VFS and model in place. When the batch is relevant
    /// or the model differs, the host revision advances once; views never
    /// observe the new files without the model or the model without the files.
    pub fn install_projects(
        &mut self,
        change: &VfsChange,
        projects: Vec<Project>,
    ) -> Result<bool, ProjectError> {
        if projects.is_empty() {
            return Err(ProjectError::Empty);
        }
        for project in &projects {
            project.validate()?;
        }
        let model_changed = self.models != projects;
        let changes = if model_changed {
            Vec::new()
        } else {
            self.text_changes(change)
        };
        if !model_changed && changes.is_empty() {
            self.vfs = Arc::clone(&change.vfs);
            return Ok(false);
        }
        let next_revision = self.revision.wrapping_add(1);
        if !Arc::ptr_eq(&self.vfs, &change.vfs) {
            self.shared.invalidate();
        }
        self.vfs = Arc::clone(&change.vfs);
        if model_changed {
            self.install_models(projects, next_revision);
        } else {
            for slot in &self.slots {
                slot.enqueue(next_revision, &changes);
            }
        }
        self.revision = next_revision;
        Ok(true)
    }

    /// Replaces the semantic project model.
    ///
    /// The model is validated before it is installed: an invalid project is
    /// rejected and the previous model, if any, stays in place. Installing an
    /// equal model is a no-op and does not create a revision; installing a
    /// different one does, because it can change every package fact.
    pub fn set_project(&mut self, project: Project) -> Result<bool, ProjectError> {
        self.set_projects(vec![project])
    }

    /// Replaces every analysis view.
    ///
    /// Every view is validated before any is installed, so a broken workspace
    /// cannot leave the host with a partial set. Installing an equal set is a
    /// no-op and does not create a revision.
    pub fn set_projects(&mut self, projects: Vec<Project>) -> Result<bool, ProjectError> {
        if projects.is_empty() {
            return Err(ProjectError::Empty);
        }
        for project in &projects {
            project.validate()?;
        }
        if self.models == projects {
            return Ok(false);
        }
        let next_revision = self.revision.wrapping_add(1);
        self.install_models(projects, next_revision);
        self.revision = next_revision;
        Ok(true)
    }

    /// Replaces the model and view slots at one revision.
    ///
    /// The caller has already validated the projects and set `self.vfs` to the
    /// snapshot the base database must use.
    fn install_models(&mut self, projects: Vec<Project>, next_revision: u64) {
        let next_project_generation = self.project_generation.wrapping_add(1);
        let mut file_views = HashMap::new();
        for (view, project) in projects.iter().enumerate() {
            for package in &project.packages {
                for file in &package.files {
                    file_views.entry(file.file).or_insert(view);
                }
            }
        }
        // Only the base view is materialized here. Every other view is created
        // when a request needs it and released when it goes idle, so installing
        // a workspace with many targets stays cheap.
        let mut slots = Vec::with_capacity(projects.len());
        for (view, project) in projects.iter().enumerate() {
            let generation = self
                .slots
                .get(view)
                .map_or(0, |slot| slot.generation().wrapping_add(1));
            let db = if view == 0 {
                Some(create_database(Some(project), &self.vfs, &self.shared))
            } else {
                None
            };
            slots.push(Arc::new(ViewSlot::new(
                Some(project.clone()),
                db,
                next_revision,
                generation,
            )));
        }
        self.models = projects;
        self.file_views = file_views;
        self.slots = slots;
        self.generated_producers = Arc::new(HashMap::new());
        self.project_generation = next_project_generation;
    }

    /// Replaces the workspace model.
    pub fn set_workspace(&mut self, workspace: Workspace) {
        self.workspace = Arc::new(workspace);
        self.revision += 1;
    }

    /// Sets the discovery state of every workspace root.
    ///
    /// Root state is reporting metadata only: it does not change analysis
    /// inputs and does not create a revision.
    pub fn set_root_state(&mut self, state: RootState) {
        let workspace = Arc::make_mut(&mut self.workspace);
        let roots: Vec<_> = workspace.roots().iter().map(|root| root.id).collect();
        for id in roots {
            workspace.set_state(id, state.clone());
        }
    }

    /// Captures an immutable snapshot of the base view for a worker.
    pub fn snapshot(&self) -> Analysis {
        self.snapshot_view(0)
    }

    /// Returns one slot for a test that models a busy worker.
    #[cfg(test)]
    pub(crate) fn test_slot(&self, view: usize) -> Arc<ViewSlot> {
        Arc::clone(&self.slots[view])
    }
}

#[cfg(test)]
mod concurrency_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use seal_vfs::{Change, ChangeBatch, FileId, FileState, TextRange, Vfs, VfsPath};
    use seal_workspace::Workspace;

    use crate::{
        AnalysisHost, CancellationToken, Cancelled, Dependency, Edition, HoverKind, Namespace,
        Package, PackageFile, Prelude, Project, SymbolKind, Visibility,
    };

    static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

    struct ProjectScratch {
        root: std::path::PathBuf,
    }

    impl ProjectScratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-ide-{name}-{}-{}",
                std::process::id(),
                NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).expect("the scratch directory is created");
            Self { root }
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("the parent directory is created");
            }
            std::fs::write(path, text).expect("the scratch file is written");
        }

        fn vfs_path(&self, relative: &str) -> VfsPath {
            VfsPath::parse(self.root.join(relative).to_str().expect("UTF-8 path"))
                .expect("the path parses")
        }
    }

    impl Drop for ProjectScratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn convert_sources(
        host: &AnalysisHost,
        sources: seal_workspace::project::ProjectSources,
    ) -> Project {
        let mut packages = Vec::new();
        for package in sources.packages {
            let files: Vec<PackageFile> = package
                .files
                .iter()
                .filter_map(|file| {
                    host.vfs().file_id(&file.path).map(|file_id| PackageFile {
                        file: file_id,
                        primary: file.primary,
                    })
                })
                .collect();
            let test = package.test;
            let bench = package.bench;
            let target = package.target;
            let env = package.env;
            let features = package.features;
            let mut converted = Package {
                name: package.name,
                edition: package.edition,
                files,
                exposed: package.exposed,
                dependencies: package
                    .dependencies
                    .into_iter()
                    .map(|dependency| Dependency {
                        alias: dependency.alias,
                        package: dependency.package,
                    })
                    .collect(),
                cfg: Default::default(),
                prelude: package.prelude.map(|prelude| Prelude {
                    package: prelude.package,
                    module: prelude.module,
                }),
                stdlib: package.stdlib,
            };
            converted.cfg.test = test;
            converted.cfg.bench = bench;
            converted.cfg.target_os = target.target_os;
            converted.cfg.target_arch = target.target_arch;
            converted.cfg.target_env = target.target_env;
            converted.cfg.pointer_width = target.pointer_width;
            converted.cfg.debug_assertions = target.debug_assertions;
            converted.cfg.env = env;
            converted.cfg.features = features;
            packages.push(converted);
        }
        let primary = sources.primary.min(packages.len().saturating_sub(1));
        Project { packages, primary }
    }

    /// Loads a real workspace through the standard library, like the server does.
    fn stdlib_project_host(
        name: &str,
        source: &str,
    ) -> (ProjectScratch, AnalysisHost, FileId, VfsPath) {
        let scratch = ProjectScratch::new(name);
        scratch.write(
            "seal.toml",
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
        );
        scratch.write("src/main.sl", source);
        let views = seal_workspace::project::load_views(&seal_fs::RealFs, &[scratch.vfs_path("")]);
        let sources = views.into_iter().next().expect("the base view loads");
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let mut batch = ChangeBatch::new();
        let mut loaded = BTreeSet::new();
        for package in &sources.packages {
            for file in &package.files {
                if !loaded.insert(file.path.clone()) {
                    continue;
                }
                let bytes = std::fs::read(file.path.as_str()).expect("the source reads");
                let state = FileState::from_bytes(&bytes, 64 * 1024 * 1024);
                assert!(
                    state.is_loaded(),
                    "{} is a valid source",
                    file.path.as_str()
                );
                batch.push(Change::SetFile {
                    path: file.path.clone(),
                    state,
                });
            }
        }
        let change = host.vfs().apply(&batch);
        host.apply_vfs_change(&change);
        let project = convert_sources(&host, sources);
        host.set_projects(vec![project])
            .expect("the project is valid");
        let main_path = scratch.vfs_path("src/main.sl");
        let main = host
            .vfs()
            .file_id(&main_path)
            .expect("the main file is loaded");
        (scratch, host, main, main_path)
    }

    fn path(value: &str) -> VfsPath {
        VfsPath::parse(value).expect("path parses")
    }

    fn open(host: &mut AnalysisHost, path: &VfsPath, text: &str, version: i32) -> FileId {
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version,
        });
        let change = host.vfs().apply(&batch);
        let id = change.vfs.file_id(path).expect("path was just registered");
        host.apply_vfs_change(&change);
        id
    }

    fn project(files: &[FileId]) -> Project {
        Project {
            packages: vec![Package {
                name: "main".to_owned(),
                edition: Edition::CURRENT,
                files: files
                    .iter()
                    .enumerate()
                    .map(|(index, file)| PackageFile {
                        file: *file,
                        primary: index == 0,
                    })
                    .collect(),
                exposed: vec![Vec::new()],
                dependencies: Vec::new(),
                cfg: Default::default(),
                prelude: None,
                stdlib: false,
            }],
            primary: 0,
        }
    }

    /// Builds the test-target view of a package whose library is `lib`.
    fn test_view(lib: FileId, check: FileId) -> Project {
        let mut view = Project {
            packages: vec![
                Package {
                    name: "demo".to_owned(),
                    edition: Edition::CURRENT,
                    files: vec![PackageFile {
                        file: lib,
                        primary: true,
                    }],
                    exposed: vec![Vec::new()],
                    dependencies: Vec::new(),
                    cfg: Default::default(),
                    prelude: None,
                    stdlib: false,
                },
                Package {
                    name: "demo-tests".to_owned(),
                    edition: Edition::CURRENT,
                    files: vec![PackageFile {
                        file: check,
                        primary: true,
                    }],
                    exposed: vec![Vec::new()],
                    dependencies: vec![Dependency {
                        alias: "demo".to_owned(),
                        package: 0,
                    }],
                    cfg: Default::default(),
                    prelude: None,
                    stdlib: false,
                },
            ],
            primary: 1,
        };
        view.packages[1].cfg.test = true;
        view
    }

    fn project_with_dependency(dependency: FileId, primary: FileId, stdlib: bool) -> Project {
        Project {
            packages: vec![
                Package {
                    name: "dep".to_owned(),
                    edition: Edition::CURRENT,
                    files: vec![PackageFile {
                        file: dependency,
                        primary: true,
                    }],
                    exposed: vec![vec!["util".to_owned()]],
                    dependencies: Vec::new(),
                    cfg: Default::default(),
                    prelude: None,
                    stdlib,
                },
                Package {
                    name: "app".to_owned(),
                    edition: Edition::CURRENT,
                    files: vec![PackageFile {
                        file: primary,
                        primary: true,
                    }],
                    exposed: vec![Vec::new()],
                    dependencies: vec![Dependency {
                        alias: "dep".to_owned(),
                        package: 0,
                    }],
                    cfg: Default::default(),
                    prelude: None,
                    stdlib: false,
                },
            ],
            primary: 1,
        }
    }

    fn host_with(text: &str) -> (AnalysisHost, FileId, VfsPath) {
        let host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let mut host = host;
        let path = path("/ws/main.sl");
        let id = open(&mut host, &path, text, 1);
        (host, id, path)
    }

    #[test]
    fn the_host_routes_each_file_to_the_view_that_defines_it() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let lib = open(
            &mut host,
            &path("/ws/src/lib.sl"),
            "public func answer() -> i32 { 42 }\n",
            1,
        );
        let check = open(
            &mut host,
            &path("/ws/tests/check.sl"),
            "@test\nfunc check() {\n  let value: i32 = \"text\";\n}\n",
            1,
        );

        let mut base = project(&[lib]);
        base.packages[0].cfg.test = true;

        host.set_projects(vec![base, test_view(lib, check)])
            .expect("both views are valid");
        assert_eq!(host.view_count(), 2);
        assert_eq!(host.view_of(lib), 0);
        assert_eq!(host.view_of(check), 1);
        assert_eq!(host.view_containing(check), Some(1));
        assert_eq!(host.project_files().len(), 2);
        assert!(
            host.set_projects(Vec::new()).is_err(),
            "a host always has a base view"
        );

        let diagnostics = host
            .snapshot_for(check)
            .file_diagnostics(check, &CancellationToken::new())
            .expect("the test view analyzes its file");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
            "the test body is type-checked: {diagnostics:?}"
        );
    }

    #[test]
    fn an_idle_view_is_released_and_rebuilt_from_the_current_text() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let lib = open(
            &mut host,
            &path("/ws/src/lib.sl"),
            "public func answer() -> i32 { 42 }\n",
            1,
        );
        let check = open(
            &mut host,
            &path("/ws/tests/check.sl"),
            "@test\nfunc check() {\n  let value: i32 = \"text\";\n}\n",
            1,
        );
        let base = project(&[lib]);
        host.set_projects(vec![base, test_view(lib, check)])
            .expect("both views are valid");

        assert!(
            host.view_loaded(0),
            "the base view is materialized when the model is installed"
        );
        assert!(
            !host.view_loaded(1),
            "an idle view costs its model, not its analysis"
        );

        let cancel = CancellationToken::new();
        let diagnostics = host
            .snapshot_for(check)
            .file_diagnostics(check, &cancel)
            .expect("the test view analyzes its file");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
            "the request materializes the view: {diagnostics:?}"
        );
        assert!(host.view_loaded(1), "the request materializes the view");

        assert!(
            !host.release_view(0),
            "the base view answers for files outside every target"
        );
        assert!(host.release_view(1), "an idle view releases its database");
        assert!(!host.view_loaded(1));
        assert!(!host.release_view(1), "releasing an idle view is a no-op");

        open(
            &mut host,
            &path("/ws/tests/check.sl"),
            "@test\nfunc check() {}\n",
            2,
        );
        let diagnostics = host
            .snapshot_for(check)
            .file_diagnostics(check, &cancel)
            .expect("the rebuilt view analyzes its file");
        assert!(
            diagnostics.is_empty(),
            "a rebuilt view reads the current text: {diagnostics:?}"
        );
    }

    #[test]
    fn an_open_document_outside_the_model_keeps_its_text() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let main = open(&mut host, &path("/ws/main.sl"), "func main() {}\n", 1);
        let extra = open(&mut host, &path("/ws/extra.sl"), "func open_extra( {\n", 1);
        host.set_projects(vec![project(&[main])])
            .expect("the model is valid");

        let cancel = CancellationToken::new();
        let diagnostics = host
            .snapshot_for(extra)
            .syntax_diagnostics(extra, &cancel)
            .expect("analysis succeeds");
        assert!(
            !diagnostics.is_empty(),
            "an open document the model dropped keeps answering from its overlay"
        );
    }

    #[test]
    fn document_symbols_describe_top_level_items() {
        let (host, file, _) =
            host_with("struct Point { x: i32 }\nfunc calculate(a: i32) -> i32 { a }\n");
        let snapshot = host.snapshot();
        let symbols = snapshot
            .document_symbols(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].name, "Point");
        assert_eq!(symbols[0].kind, SymbolKind::Struct);
        assert_eq!(symbols[1].name, "calculate");
        assert_eq!(symbols[1].kind, SymbolKind::Function);
        for symbol in &symbols {
            assert!(symbol.range.start <= symbol.selection_range.start);
            assert!(symbol.selection_range.end <= symbol.range.end);
            assert!(!symbol.range.is_empty());
        }
    }

    #[test]
    fn document_symbols_nest_the_associated_items_of_traits_and_impls() {
        let (host, file, _) = host_with(
            "trait Limit {\n  const MAX: i32;\n  const MIN: i32 = 0;\n  type Output;\n  func get(self: *Self) -> i32;\n}\nstruct Counter { hits: i32 }\nimpl Limit for Counter {\n  type Output = i32;\n  const MAX: i32 = 42;\n  func get(self: *Counter) -> i32 { (*self).hits }\n}\nimpl Counter {\n  const SIZE: usize = 7;\n}\n",
        );
        let snapshot = host.snapshot();
        let symbols = snapshot
            .document_symbols(file, &CancellationToken::new())
            .expect("analysis succeeds");

        let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Limit", "Counter", "impl Limit for Counter", "impl Counter"]
        );

        let constants: Vec<(&str, SymbolKind)> = symbols[0]
            .children
            .iter()
            .map(|child| (child.name.as_str(), child.kind))
            .collect();
        assert_eq!(
            constants,
            vec![
                ("MAX", SymbolKind::Constant),
                ("MIN", SymbolKind::Constant),
                ("Output", SymbolKind::TypeAlias),
                ("get", SymbolKind::Function),
            ],
            "the trait lists its items in source order"
        );

        let implementation = &symbols[2];
        assert_eq!(implementation.kind, SymbolKind::Other);
        let members: Vec<(&str, SymbolKind)> = implementation
            .children
            .iter()
            .map(|child| (child.name.as_str(), child.kind))
            .collect();
        assert_eq!(
            members,
            vec![
                ("Output", SymbolKind::TypeAlias),
                ("MAX", SymbolKind::Constant),
                ("get", SymbolKind::Function),
            ],
            "the implementation lists its items in source order"
        );
        assert_eq!(
            symbols[3]
                .children
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            vec!["SIZE"]
        );

        for symbol in &symbols {
            assert!(symbol.range.start <= symbol.selection_range.start);
            assert!(symbol.selection_range.end <= symbol.range.end);
            for child in &symbol.children {
                assert!(
                    symbol.range.start <= child.range.start && child.range.end <= symbol.range.end,
                    "{} is inside {}",
                    child.name,
                    symbol.name
                );
            }
        }
    }

    #[test]
    fn broken_input_still_produces_symbols_and_diagnostics() {
        let (host, file, _) = host_with("func calculate(");
        let snapshot = host.snapshot();
        let symbols = snapshot
            .document_symbols(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "calculate");

        let diagnostics = snapshot
            .syntax_diagnostics(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(!diagnostics.is_empty());
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.range.end <= 15)
        );
    }

    #[test]
    fn an_edit_produces_a_new_revision_and_new_results() {
        let (mut host, file, path) = host_with("func original() {}\n");
        assert_eq!(host.revision(), 1);
        let before = host
            .snapshot()
            .document_symbols(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(before[0].name, "original");

        open(&mut host, &path, "func replacement() {}\n", 2);
        let after = host.snapshot();
        assert_eq!(after.revision(), 2);
        let new = after
            .document_symbols(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(new[0].name, "replacement");
    }

    #[test]
    fn a_multi_file_batch_is_one_revision_and_reuses_unrelated_parses() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let first = open(&mut host, &path("/ws/first.sl"), "func first() {}\n", 1);
        let second = open(&mut host, &path("/ws/second.sl"), "func second() {}\n", 1);
        let unrelated = open(&mut host, &path("/ws/unrelated.sl"), "func other() {}\n", 1);
        host.set_project(project(&[first, second, unrelated]))
            .expect("the project is valid");
        let before = host.snapshot();
        let before_first = before
            .database()
            .parse(first)
            .expect("the first file parses");
        let before_second = before
            .database()
            .parse(second)
            .expect("the second file parses");
        let before_unrelated = before
            .database()
            .parse(unrelated)
            .expect("the unrelated file parses");
        drop(before);

        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path("/ws/first.sl"),
            text: Arc::from("func first_changed() {}\n"),
            version: 2,
        });
        batch.push(Change::SetOverlay {
            path: path("/ws/second.sl"),
            text: Arc::from("func second_changed() {}\n"),
            version: 2,
        });
        let change = host.vfs().apply(&batch);
        let revision = host.revision();
        host.apply_vfs_change(&change);
        assert_eq!(
            host.revision(),
            revision + 1,
            "one save batch advances the host revision once"
        );
        let after = host.snapshot();
        assert_eq!(after.revision(), revision + 1);
        let db = after.database();
        assert!(!Arc::ptr_eq(
            &before_first,
            &db.parse(first).expect("the first file reparses")
        ));
        assert!(!Arc::ptr_eq(
            &before_second,
            &db.parse(second).expect("the second file reparses")
        ));
        assert!(
            Arc::ptr_eq(
                &before_unrelated,
                &db.parse(unrelated).expect("the unrelated file parses")
            ),
            "an edit batch leaves unrelated parses valid"
        );
        assert_eq!(db.text(first).as_deref(), Some("func first_changed() {}\n"));
        assert_eq!(
            db.text(second).as_deref(),
            Some("func second_changed() {}\n")
        );
    }

    #[test]
    fn installing_a_project_and_file_batch_is_one_revision() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let first = open(&mut host, &path("/ws/first.sl"), "func first() {}\n", 1);
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetFile {
            path: path("/ws/later.sl"),
            state: FileState::loaded("func later() {}\n"),
        });
        let change = host.vfs().apply(&batch);
        let later = change
            .vfs
            .file_id(&path("/ws/later.sl"))
            .expect("the new file has an id");
        let projects = vec![project(&[first, later])];
        let revision = host.revision();
        assert!(
            host.install_projects(&change, projects)
                .expect("the project is valid")
        );
        assert_eq!(
            host.revision(),
            revision + 1,
            "the file batch and model installation share one revision"
        );
        let snapshot = host.snapshot();
        assert_eq!(snapshot.revision(), revision + 1);
        let symbols = snapshot
            .document_symbols(later, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(symbols[0].name, "later");

        let models: Vec<Project> = host.projects().cloned().collect();
        let empty = host.vfs().apply(&ChangeBatch::new());
        assert!(!host.install_projects(&empty, models).expect("valid"));
        assert_eq!(
            host.revision(),
            revision + 1,
            "an identical install is a no-op"
        );
    }

    #[test]
    fn generated_documents_are_query_outputs_without_input_writes() {
        const SOURCE: &str = "use std::supermacro::DeriveInput;\n\
use std::supermacro::Expansion;\n\
use std::supermacro::ImplBuilder;\n\
use std::supermacro::Items;\n\
use std::supermacro::Outcome;\n\
use std::supermacro::failed;\n\
use std::supermacro::items;\n\
use std::supermacro::ok;\n\
\n\
@supermacro(form = derive, capabilities(emit))\n\
func mark_USER(input: DeriveInput) -> Outcome<Items> {\n\
  let _ = input;\n\
  let builder = ImplBuilder::new(quote_text(\"User\"));\n\
  let _ = builder.self_type(quote_text(\"User\"));\n\
  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { 7 }\"));\n\
  let decl = match builder.build() {\n\
    Result::Ok(decl) => decl,\n\
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }\n\
  };\n\
  let list = items();\n\
  let _ = list.push(decl);\n\
  ok(Expansion::of(list.to_tokens()))\n\
}\n\
\n\
@derive(mark_USER)\n\
public struct User { id: i32 }\n\
\n\
public func use_it(user: *User) -> i32 { user.probe_USER() }\n";
        let (_scratch, mut host, file, file_path) =
            stdlib_project_host("generated-query-outputs", SOURCE);
        let snapshot = host.snapshot();
        let expansions = snapshot.expansions().expect("the package lowers");
        let generated: Vec<FileId> = expansions
            .files()
            .iter()
            .map(|entry| entry.file)
            .filter(|file| file.is_synthetic())
            .collect();
        assert!(
            !generated.is_empty(),
            "the derive produces a document: {:?}",
            expansions.files()
        );
        let db = snapshot.database();
        let count = db.file_count();
        for id in &generated {
            assert!(db.parse(*id).is_some());
            assert!(db.text(*id).is_some());
            assert!(seal_ide_db::Db::file(db, *id).is_some());
            assert!(snapshot.file_text(*id).is_some());
        }
        assert_eq!(
            db.file_count(),
            count,
            "generated documents never enter the input table"
        );
        let second = host.snapshot();
        assert!(
            second.file_text(generated[0]).is_some(),
            "a second snapshot resolves the document without mutating inputs"
        );
        drop(snapshot);
        drop(second);

        open(
            &mut host,
            &file_path,
            "public struct User { id: i32 }\npublic func main() -> i32 { 0 }\n",
            2,
        );
        let after = host.snapshot();
        let db = after.database();
        assert!(
            db.parse(generated[0]).is_none(),
            "removing the invocation removes the old document"
        );
        assert!(db.text(generated[0]).is_none());
        assert!(db.package_of(generated[0]).is_none());
        assert!(
            after
                .expansions()
                .expect("the package still lowers")
                .for_file(generated[0])
                .is_none()
        );
        assert_eq!(db.file_count(), count);
        assert!(db.parse(file).is_some());
    }

    #[test]
    fn generated_document_bodies_are_checked_and_described_in_place() {
        const SOURCE: &str = "use std::supermacro::DeriveInput;\n\
use std::supermacro::Expansion;\n\
use std::supermacro::ImplBuilder;\n\
use std::supermacro::Items;\n\
use std::supermacro::Outcome;\n\
use std::supermacro::failed;\n\
use std::supermacro::items;\n\
use std::supermacro::ok;\n\
\n\
@supermacro(form = derive, capabilities(emit))\n\
func mark_USER(input: DeriveInput) -> Outcome<Items> {\n\
  let _ = input;\n\
  let builder = ImplBuilder::new(quote_text(\"User\"));\n\
  let _ = builder.self_type(quote_text(\"User\"));\n\
  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { true }\"));\n\
  let decl = match builder.build() {\n\
    Result::Ok(decl) => decl,\n\
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }\n\
  };\n\
  let list = items();\n\
  let _ = list.push(decl);\n\
  ok(Expansion::of(list.to_tokens()))\n\
}\n\
\n\
@derive(mark_USER)\n\
public struct User { id: i32 }\n\
\n\
public func use_it(user: *User) -> i32 { user.probe_USER() }\n";
        let (_scratch, host, _file, _path) =
            stdlib_project_host("generated-document-semantics", SOURCE);
        let snapshot = host.snapshot();
        let expansions = snapshot.expansions().expect("the package lowers");
        let document = expansions
            .files()
            .iter()
            .find(|document| document.text.contains("probe_USER"))
            .expect("the derive produces its document");
        let db = snapshot.database();
        let diagnostics = db
            .file_body_diagnostics(document.file)
            .expect("the generated document body is checked");
        assert!(
            diagnostics.for_file(document.file).next().is_some(),
            "the generated body's mismatched return type is reported: {:?}",
            diagnostics.entries()
        );
        let combined = db
            .expansion_diagnostics(document.file)
            .expect("generated diagnostics are available");
        assert!(
            combined.iter().any(|diagnostic| diagnostics
                .for_file(document.file)
                .any(|body| body == diagnostic)),
            "the generated diagnostic view includes the body diagnostic: {combined:?}"
        );
        let semantics = db
            .semantic_snapshot(document.file)
            .expect("the generated document has a snapshot");
        let probe = u32::try_from(document.text.find("probe_USER").expect("the name"))
            .expect("the document is small");
        let returned = semantics
            .file
            .returns()
            .iter()
            .find(|fact| fact.range.start == probe)
            .unwrap_or_else(|| {
                panic!(
                    "the generated method has return facts at {probe}: {:?}",
                    semantics.file.returns()
                )
            });
        assert_eq!(returned.ty.as_deref(), Some("i32"));
        assert!(
            document
                .tokens
                .iter()
                .any(|token| matches!(token.origin, seal_ide_db::TokenOrigin::Template(_)))
                || document
                    .tokens
                    .iter()
                    .any(|token| matches!(token.origin, seal_ide_db::TokenOrigin::Caller(_))),
            "generated tokens keep their provenance: {:?}",
            document.tokens
        );
    }

    #[test]
    fn a_salsa_cancel_inside_generated_diagnostics_is_stale() {
        const SOURCE: &str = "use std::supermacro::DeriveInput;\n\
use std::supermacro::Expansion;\n\
use std::supermacro::ImplBuilder;\n\
use std::supermacro::Items;\n\
use std::supermacro::Outcome;\n\
use std::supermacro::failed;\n\
use std::supermacro::items;\n\
use std::supermacro::ok;\n\
\n\
@supermacro(form = derive, capabilities(emit))\n\
func mark_USER(input: DeriveInput) -> Outcome<Items> {\n\
  let _ = input;\n\
  let builder = ImplBuilder::new(quote_text(\"User\"));\n\
  let _ = builder.self_type(quote_text(\"User\"));\n\
  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { 7 }\"));\n\
  let decl = match builder.build() {\n\
    Result::Ok(decl) => decl,\n\
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }\n\
  };\n\
  let list = items();\n\
  let _ = list.push(decl);\n\
  ok(Expansion::of(list.to_tokens()))\n\
}\n\
\n\
@derive(mark_USER)\n\
public struct User { id: i32 }\n\
\n\
public func use_it(user: *User) -> i32 { user.probe_USER() }\n";
        let (_scratch, host, file, _path) =
            stdlib_project_host("generated-diagnostics-cancellation", SOURCE);
        let snapshot = host.snapshot();
        crate::analysis::set_before_expansion_diagnostics_hook(|| {
            std::panic::resume_unwind(Box::new(salsa::Cancelled::PendingWrite));
        });
        let result = snapshot.file_diagnostics(file, &CancellationToken::new());
        assert!(
            matches!(result, Err(Cancelled::Stale)),
            "a cancellation unwind inside the generated diagnostic query is reported as stale"
        );
    }

    #[test]
    fn identical_text_does_not_create_a_revision() {
        let (mut host, _, path) = host_with("func stable() {}\n");
        assert_eq!(host.revision(), 1);
        open(&mut host, &path, "func stable() {}\n", 2);
        assert_eq!(host.revision(), 1);
    }

    #[test]
    fn closing_a_document_removes_its_analysis() {
        let (mut host, file, path) = host_with("func gone() {}\n");
        let mut batch = ChangeBatch::new();
        batch.push(Change::CloseOverlay { path });
        let change = host.vfs().apply(&batch);
        host.apply_vfs_change(&change);
        assert!(host.vfs().text(file).is_none());
        let snapshot = host.snapshot();
        assert!(
            snapshot
                .document_symbols(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
        assert!(
            snapshot
                .syntax_diagnostics(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
    }

    #[test]
    fn a_cancelled_token_stops_the_feature() {
        let (host, file, _) = host_with("func calculate() {}\n");
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            host.snapshot().document_symbols(file, &token),
            Err(Cancelled::Requested)
        );
    }

    #[test]
    fn a_package_scope_lists_its_declarations() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let main = open(
            &mut host,
            &path("/ws/main.sl"),
            "module app;\npublic struct Point { x: i32 }\n",
            1,
        );
        let util = open(
            &mut host,
            &path("/ws/util.sl"),
            "module util;\nuse app::Point;\ninternal func helper() {}\n",
            1,
        );
        host.set_project(project(&[main, util]))
            .expect("the project is valid");
        let snapshot = host.snapshot();

        let scope = snapshot
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file belongs to a module");
        assert_eq!(scope.path, vec!["app"]);
        assert_eq!(scope.entries.len(), 1);
        assert_eq!(scope.entries[0].name, "Point");
        assert_eq!(scope.entries[0].kind, SymbolKind::Struct);
        assert_eq!(scope.entries[0].namespace, Namespace::Type);
        assert_eq!(scope.entries[0].visibility, Visibility::Public);

        let scope = snapshot
            .module_scope(util, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file belongs to a module");
        assert_eq!(scope.path, vec!["util"]);
        assert_eq!(scope.entries[0].name, "helper");
        assert_eq!(scope.entries[0].visibility, Visibility::Internal);
    }

    #[test]
    fn a_body_edit_keeps_the_scope_and_a_rename_changes_it() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let main_path = path("/ws/main.sl");
        let main = open(&mut host, &main_path, "func calculate() -> i32 { 1 }\n", 1);
        host.set_project(project(&[main]))
            .expect("the project is valid");
        let before = host
            .snapshot()
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file belongs to the root");
        assert!(before.path.is_empty());

        open(&mut host, &main_path, "func calculate() -> i32 { 2 }\n", 2);
        let after = host
            .snapshot()
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file belongs to the root");
        assert_eq!(before, after);

        open(&mut host, &main_path, "func renamed() -> i32 { 2 }\n", 3);
        let renamed = host
            .snapshot()
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file belongs to the root");
        assert_ne!(before, renamed);
        assert_eq!(renamed.entries[0].name, "renamed");
    }

    #[test]
    fn a_header_diagnostic_is_filtered_to_its_file() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(
            &mut host,
            &path("/ws/app.sl"),
            "module app;\ninternal func present() {}\n",
            1,
        );
        let util = open(
            &mut host,
            &path("/ws/util.sl"),
            "module util;\nuse app::missing;\n",
            1,
        );
        host.set_project(project(&[app, util]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let diagnostics = snapshot
            .header_diagnostics(util, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("E2073")),
            "{diagnostics:?}"
        );
        assert!(
            snapshot
                .header_diagnostics(app, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
    }

    #[test]
    fn a_cancelled_scope_request_is_an_answer() {
        let (host, file, _) = host_with("func calculate() {}\n");
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            host.snapshot().module_scope(file, &token),
            Err(Cancelled::Requested)
        );
        assert_eq!(
            host.snapshot().header_diagnostics(file, &token),
            Err(Cancelled::Requested)
        );
    }

    #[test]
    fn set_project_changes_the_revision_only_when_the_model_changes() {
        let (mut host, file, _) = host_with("func main() {}\n");
        let model = project(&[file]);
        assert_eq!(host.set_project(model.clone()), Ok(true));
        let before = host.revision();
        assert_eq!(host.set_project(model.clone()), Ok(false));
        assert_eq!(host.revision(), before);
        let mut changed = project(&[file]);
        changed.packages[0].name = "other".to_owned();
        assert_eq!(host.set_project(changed), Ok(true));
        assert_eq!(host.revision(), before + 1);
        let mut invalid = project(&[file]);
        invalid.packages.clear();
        assert!(host.set_project(invalid).is_err());
        assert_eq!(host.revision(), before + 1);
        assert!(
            host.snapshot()
                .module_scope(file, &CancellationToken::new())
                .expect("the previous model stays installed")
                .is_some()
        );
    }

    #[test]
    fn a_file_outside_the_project_has_no_scope_or_header_diagnostics() {
        let (host, file, _) = host_with("func main() {}\n");
        assert!(
            host.snapshot()
                .module_scope(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none()
        );
        assert!(
            host.snapshot()
                .header_diagnostics(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
    }

    const APP: &str = "module app;\n/// A point.\npublic struct Point { x: i32 }\npublic enum Shape { Circle }\npublic func origin() -> Point { Point { x: 0 } }\n";
    const UTIL: &str = "module app::util;\npublic func helper() {}\n";
    const MAIN: &str = "module app::main;\nuse app::Point;\nuse app::origin;\nuse app::util;\nuse app::Shape::Circle;\nfunc compute(point: Point) -> i32 { point.x }\n";

    fn offset(text: &str, needle: &str) -> u32 {
        u32::try_from(text.find(needle).expect("the needle is present")).expect("the text is small")
    }

    fn navigation_host() -> (AnalysisHost, FileId, FileId, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/app.sl"), APP, 1);
        let util = open(&mut host, &path("/ws/util.sl"), UTIL, 1);
        let main = open(&mut host, &path("/ws/main.sl"), MAIN, 1);
        host.set_project(project(&[app, util, main]))
            .expect("the project is valid");
        (host, app, util, main)
    }

    #[test]
    fn definition_follows_an_import_to_its_declaration() {
        let (host, app, _, main) = navigation_host();
        let target = host
            .snapshot()
            .definition(main, offset(MAIN, "Point"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the import resolves");
        assert_eq!(target.file, app);
        assert_eq!(target.name, "Point");
        assert_eq!(target.kind, SymbolKind::Struct);
        let name = offset(APP, "Point");
        assert_eq!(target.selection_range, TextRange::new(name, name + 5));
        assert!(target.range.start <= name && target.range.end >= name + 5);
    }

    #[test]
    fn a_declaration_navigates_to_itself() {
        let (host, app, _, _) = navigation_host();
        let target = host
            .snapshot()
            .definition(app, offset(APP, "Point"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the declaration is its own target");
        assert_eq!(target.file, app);
        assert_eq!(target.name, "Point");
    }

    #[test]
    fn definition_reaches_a_method_call_and_a_field_access() {
        const SOURCE: &str = "module app;\npublic struct Point { x: i32 }\nimpl Point { public func get_x(self: Point) -> i32 { self.x } }\nfunc read(point: Point) -> i32 { point.get_x() }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let main = open(&mut host, &path("/ws/main.sl"), SOURCE, 1);
        host.set_project(project(&[main]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let method = snapshot
            .definition(
                main,
                offset(SOURCE, "point.get_x") + "point.".len() as u32,
                &CancellationToken::new(),
            )
            .expect("analysis succeeds")
            .expect("the method call resolves");
        assert_eq!(method.file, main);
        assert_eq!(method.name, "get_x");
        assert_eq!(method.kind, SymbolKind::Function);
        let declared = offset(SOURCE, "get_x(self");
        assert_eq!(
            method.selection_range,
            TextRange::new(declared, declared + "get_x".len() as u32)
        );
        assert!(
            method.range.start <= declared && method.range.end >= declared,
            "the range covers the declaration: {:?}",
            method.range
        );
        let field = snapshot
            .definition(
                main,
                offset(SOURCE, "self.x") + "self.".len() as u32,
                &CancellationToken::new(),
            )
            .expect("analysis succeeds")
            .expect("the field access resolves");
        assert_eq!(field.file, main);
        assert_eq!(field.name, "x");
        let declared = offset(SOURCE, "x: i32");
        assert_eq!(
            field.selection_range,
            TextRange::new(declared, declared + "x".len() as u32)
        );
    }

    #[test]
    fn declaration_and_type_definition_answer_a_type_import() {
        let (host, app, _, main) = navigation_host();
        let snapshot = host.snapshot();
        let point = offset(MAIN, "Point");
        let declaration = snapshot
            .declaration(main, point, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the declaration answers");
        assert_eq!(declaration.file, app);
        assert!(
            snapshot
                .type_definition(main, point, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_some()
        );
        assert!(
            snapshot
                .type_definition(main, offset(MAIN, "origin"), &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none(),
            "a function has no header-level type"
        );
        assert!(
            snapshot
                .type_definition(main, offset(MAIN, "util"), &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none()
        );
    }

    #[test]
    fn definition_reaches_a_module_declaration() {
        let (host, _, util, main) = navigation_host();
        let target = host
            .snapshot()
            .definition(main, offset(MAIN, "util"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the module import resolves");
        assert_eq!(target.file, util);
        assert_eq!(target.name, "app::util");
        let start = offset(UTIL, "app::util");
        assert_eq!(
            target.selection_range,
            TextRange::new(
                start,
                start + u32::try_from("app::util".len()).expect("small")
            )
        );
    }

    #[test]
    fn definition_reaches_an_enum_variant() {
        let (host, app, _, main) = navigation_host();
        let snapshot = host.snapshot();
        let target = snapshot
            .definition(main, offset(MAIN, "Circle"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the variant import resolves");
        assert_eq!(target.file, app);
        assert_eq!(target.name, "Circle");
        assert_eq!(target.selection_range.start, offset(APP, "Circle"));

        let hover = snapshot
            .hover(app, offset(APP, "Circle"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the variant hovers");
        assert_eq!(hover.kind, HoverKind::Variant);
        assert!(
            hover.headline.contains("Shape::Circle"),
            "{}",
            hover.headline
        );
        assert!(
            hover
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.starts_with("Circle")),
            "{hover:?}"
        );
        assert_eq!(hover.range.start, offset(APP, "Circle"));
    }

    #[test]
    fn a_variant_path_and_an_imported_variant_name_the_same_declaration() {
        let (host, app, main) = hover_fixture();
        let snapshot = host.snapshot();
        let imported = snapshot
            .definition(
                main,
                offset(HOVER_MAIN, "Circle"),
                &CancellationToken::new(),
            )
            .expect("analysis succeeds")
            .expect("the imported variant resolves");
        let body = u32::try_from(HOVER_MAIN.rfind("Circle").expect("the variant path"))
            .expect("the text is small");
        let hover = snapshot
            .hover(main, body, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the variant path hovers");
        assert_eq!(imported.file, app);
        assert_eq!(hover.kind, HoverKind::Variant);
        assert!(
            matches!(
                &hover.subject,
                crate::HoverSubject::Declaration(key) if key.file == app
            ),
            "{hover:?}"
        );
    }

    const SELF_APP: &str = "struct Counter { hits: i32 }\n\
        enum Mode { Idle, Busy(i32) }\n\
        impl Counter {\n\
          func read(self) -> i32 { self.hits }\n\
          func bump(*mut self) -> Self { Self { hits: (*self).hits } }\n\
          func at(value: i32) -> Self { Self { hits: value } }\n\
          func build() -> Self { Self::at(3) }\n\
        }\n\
        impl Mode {\n\
          func idle() -> Self { Self::Idle }\n\
          func code(self: *Self) -> i32 { match *self { Self::Idle => 0, Self::Busy(value) => value } }\n\
        }\n";

    fn self_host() -> (AnalysisHost, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/self.sl"), SELF_APP, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        (host, file)
    }

    #[test]
    fn shorthand_receivers_resolve_their_parameter_and_concrete_self_resolves_its_type() {
        let (host, file) = self_host();
        let snapshot = host.snapshot();
        let token = CancellationToken::new();
        let counter = u32::try_from(SELF_APP.find("struct Counter").expect("the struct"))
            .expect("the text is small")
            + 7;
        let mode = u32::try_from(SELF_APP.find("enum Mode").expect("the enum"))
            .expect("the text is small")
            + 5;

        let read_receiver = offset(SELF_APP, "self) -> i32");
        let read_usage = offset(SELF_APP, "self.hits");
        let read_target = snapshot
            .definition(file, read_usage, &token)
            .expect("analysis succeeds")
            .expect("the shorthand usage resolves");
        assert_eq!(read_target.selection_range.start, read_receiver);
        let read_hover = hover_at_offset(&host, file, read_usage);
        assert_eq!(read_hover.kind, HoverKind::Parameter);
        assert!(read_hover.headline.contains("self"), "{read_hover:?}");
        assert_eq!(
            hover_at_offset(&host, file, read_receiver).kind,
            HoverKind::Parameter
        );

        let bump_receiver = offset(SELF_APP, "self) -> Self");
        let bump_self = offset(SELF_APP, "(*self).hits") + 2;
        let bump_target = snapshot
            .definition(file, bump_self, &token)
            .expect("analysis succeeds")
            .expect("the exclusive shorthand usage resolves");
        assert_eq!(bump_target.selection_range.start, bump_receiver);
        assert_eq!(
            hover_at_offset(&host, file, bump_receiver).kind,
            HoverKind::Parameter
        );

        let literal = offset(SELF_APP, "Self { hits: (*self)");
        let literal_target = snapshot
            .definition(file, literal, &token)
            .expect("analysis succeeds")
            .expect("Self construction resolves");
        assert_eq!(literal_target.selection_range.start, counter);
        let literal_hover = hover_at_offset(&host, file, literal);
        assert_eq!(literal_hover.kind, HoverKind::Struct);
        assert!(
            literal_hover.headline.contains("Counter"),
            "{literal_hover:?}"
        );
        assert_eq!(literal_hover.range.start, literal);

        let typed = offset(SELF_APP, "-> Self { Self { hits: value") + 3;
        let typed_target = snapshot
            .definition(file, typed, &token)
            .expect("analysis succeeds")
            .expect("the written Self type resolves");
        assert_eq!(typed_target.selection_range.start, counter);
        assert_eq!(hover_at_offset(&host, file, typed).kind, HoverKind::Struct);

        let associated = offset(SELF_APP, "Self::at(3)");
        let associated_self = snapshot
            .definition(file, associated, &token)
            .expect("analysis succeeds")
            .expect("the Self of an associated call resolves");
        assert_eq!(associated_self.selection_range.start, counter);
        let associated_hover = hover_at_offset(&host, file, associated);
        assert_eq!(associated_hover.kind, HoverKind::Struct);
        assert!(
            associated_hover.headline.contains("Counter"),
            "{associated_hover:?}"
        );
        let function_hover = hover_at_offset(&host, file, associated + 6);
        assert_ne!(function_hover.kind, HoverKind::Struct);
        assert!(function_hover.headline.contains("at"), "{function_hover:?}");

        let variant_self = offset(SELF_APP, "Self::Idle }");
        let variant_target = snapshot
            .definition(file, variant_self, &token)
            .expect("analysis succeeds")
            .expect("the enum Self resolves");
        assert_eq!(variant_target.selection_range.start, mode);
        let variant_hover = hover_at_offset(&host, file, variant_self);
        assert_eq!(variant_hover.kind, HoverKind::Enum);
        assert!(variant_hover.headline.contains("Mode"), "{variant_hover:?}");
        assert_eq!(variant_hover.range.start, variant_self);
        let idle_hover = hover_at_offset(&host, file, variant_self + 6);
        assert_eq!(idle_hover.kind, HoverKind::Variant);

        let pattern_self = offset(SELF_APP, "Self::Busy(value)");
        assert_eq!(
            snapshot
                .definition(file, pattern_self, &token)
                .expect("analysis succeeds")
                .expect("the pattern Self resolves")
                .selection_range
                .start,
            mode
        );
        assert_eq!(
            hover_at_offset(&host, file, pattern_self).kind,
            HoverKind::Enum
        );
    }

    #[test]
    fn self_in_a_trait_default_resolves_the_trait_declaration() {
        const SOURCE: &str = "trait Maker {\n\
            func make() -> Self;\n\
            func twice() -> Self { Self::make() }\n\
        }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/trait.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let token = CancellationToken::new();
        let maker =
            u32::try_from(SOURCE.find("Maker").expect("the trait")).expect("the text is small");
        let associated = offset(SOURCE, "Self::make()");
        let target = snapshot
            .definition(file, associated, &token)
            .expect("analysis succeeds")
            .expect("the trait Self resolves");
        assert_eq!(target.selection_range.start, maker);
        let hover = hover_at_offset(&host, file, associated);
        assert_eq!(hover.kind, HoverKind::Trait);
        assert!(hover.headline.contains("Maker"), "{hover:?}");
        assert_eq!(hover.range.start, associated);
        assert_eq!(
            hover_at_offset(&host, file, offset(SOURCE, "-> Self;") + 3).kind,
            HoverKind::Trait
        );
    }

    #[test]
    fn shorthand_field_init_resolves_the_value_binding_or_const() {
        const SOURCE: &str = "const LIMIT: i32 = 5;\n\
            struct Point { x: i32, LIMIT: i32, local: i32 }\n\
            func main(x: i32) -> Point {\n\
              let local = 7;\n\
              Point { x, LIMIT, local }\n\
            }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/shorthand.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let token = CancellationToken::new();

        let parameter = offset(SOURCE, "x: i32)");
        let parameter_use = offset(SOURCE, "x, LIMIT");
        let resolved = snapshot
            .definition(file, parameter_use, &token)
            .expect("analysis succeeds")
            .expect("the shorthand parameter resolves");
        assert_eq!(resolved.selection_range.start, parameter);
        let parameter_hover = hover_at_offset(&host, file, parameter_use);
        assert_eq!(parameter_hover.kind, HoverKind::Parameter);
        assert!(
            parameter_hover.headline.contains('x'),
            "{parameter_hover:?}"
        );

        let constant = offset(SOURCE, "LIMIT: i32 = 5");
        let constant_use = offset(SOURCE, "LIMIT, local");
        let resolved = snapshot
            .definition(file, constant_use, &token)
            .expect("analysis succeeds")
            .expect("the shorthand constant resolves");
        assert_eq!(resolved.selection_range.start, constant);
        assert_eq!(
            hover_at_offset(&host, file, constant_use).kind,
            HoverKind::Const
        );

        let local = offset(SOURCE, "local = 7");
        let local_use = offset(SOURCE, "local }");
        let resolved = snapshot
            .definition(file, local_use, &token)
            .expect("analysis succeeds")
            .expect("the shorthand local resolves");
        assert_eq!(resolved.selection_range.start, local);
        assert_eq!(
            hover_at_offset(&host, file, local_use).kind,
            HoverKind::Local
        );
    }

    #[test]
    fn a_duplicate_declaration_resolves_to_the_kept_one() {
        const DUP: &str = "module app;\npublic func twice() {}\npublic func twice() {}\n";
        const USE: &str = "use app::twice;\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/dup.sl"), DUP, 1);
        let main = open(&mut host, &path("/ws/dup_main.sl"), USE, 1);
        host.set_project(project(&[app, main]))
            .expect("the project is valid");
        let target = host
            .snapshot()
            .definition(main, offset(USE, "twice"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the import resolves");
        let first = u32::try_from(DUP.find("twice").expect("the kept declaration"))
            .expect("the text is small");
        assert_eq!(target.selection_range.start, first);
    }

    #[test]
    fn hover_describes_the_declaration_and_its_docs() {
        let (host, app, _, _) = navigation_host();
        let hover = host
            .snapshot()
            .hover(app, offset(APP, "Point"), &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the name hovers");
        assert_eq!(hover.kind, HoverKind::Struct);
        assert!(
            hover
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.starts_with("public struct Point")),
            "{hover:?}"
        );
        assert!(
            hover
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("A point.")),
            "{hover:?}"
        );
        assert_eq!(
            hover.range,
            TextRange::new(offset(APP, "Point"), offset(APP, "Point") + 5)
        );
    }

    #[test]
    fn unbound_positions_answer_nothing() {
        let (host, _, _, main) = navigation_host();
        let snapshot = host.snapshot();
        let body = offset(MAIN, "point.x");
        let target = snapshot
            .definition(main, body, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the semantic fallback resolves a body local");
        assert_eq!(target.selection_range.start, offset(MAIN, "point"));
        let whitespace = u32::try_from(MAIN.find(' ').expect("a space")).expect("small");
        assert!(
            snapshot
                .definition(main, whitespace, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none()
        );
        assert!(
            snapshot
                .hover(main, whitespace, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none()
        );
    }

    #[test]
    fn a_file_outside_the_project_answers_nothing() {
        let (host, outside, _) = host_with("func standalone() {}\n");
        assert!(
            host.snapshot()
                .definition(
                    outside,
                    offset("func standalone() {}\n", "standalone"),
                    &CancellationToken::new()
                )
                .expect("analysis succeeds")
                .is_none()
        );
    }

    #[test]
    fn a_cancelled_navigation_request_is_an_answer() {
        let (host, _, _, main) = navigation_host();
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            host.snapshot().definition(main, 0, &token),
            Err(Cancelled::Requested)
        );
        assert_eq!(
            host.snapshot().hover(main, 0, &token),
            Err(Cancelled::Requested)
        );
    }

    #[test]
    fn syntax_and_header_diagnostics_are_one_ordered_list() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let main = open(
            &mut host,
            &path("/ws/main.sl"),
            "module main;\nuse app::Point;\nfunc use_point(p: Point) {}\n",
            1,
        );
        let app = open(
            &mut host,
            &path("/ws/app.sl"),
            "module app;\npublic struct Point { x: i32 }\n",
            1,
        );
        host.set_project(project(&[main, app]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        assert!(
            snapshot
                .syntax_header_diagnostics(main, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
        drop(snapshot);

        open(&mut host, &path("/ws/app.sl"), "module app;\n", 2);
        let snapshot = host.snapshot();
        let diagnostics = snapshot
            .syntax_header_diagnostics(main, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(!diagnostics.is_empty());
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.range.end <= 60)
        );
        assert!(diagnostics.windows(2).all(|pair| {
            let left = (
                pair[0].range.start,
                pair[0].range.end,
                pair[0].code.as_deref(),
                pair[0].message.as_str(),
                pair[0].severity,
            );
            let right = (
                pair[1].range.start,
                pair[1].range.end,
                pair[1].code.as_deref(),
                pair[1].message.as_str(),
                pair[1].severity,
            );
            left < right
        }));
        assert_eq!(
            snapshot.file_diagnostics(main, &CancellationToken::new()),
            Ok(diagnostics)
        );
    }

    #[test]
    fn a_stdlib_macro_helper_body_does_not_resolve_a_caller_local() {
        let source = "public func main() {\n\
            \x20 let message = \"ok\";\n\
            \x20 match Option::Some(message) {\n\
            \x20   Option::Some(message) => { assert_eq!(message, \"ok\"); }\n\
            \x20   Option::None => panic(\"none\"),\n\
            \x20 }\n\
            }\n";
        let (_scratch, host, main, _) = stdlib_project_host("macro-helper-caller-local", source);
        let diagnostics = host
            .snapshot()
            .file_diagnostics(main, &CancellationToken::new())
            .expect("the body analyzes without panicking");
        assert!(
            diagnostics.is_empty(),
            "the assertion macro helper keeps its own scope: {diagnostics:?}"
        );
    }

    #[test]
    fn body_diagnostics_report_type_errors_and_merge_into_the_file_list() {
        let (mut host, file, _) =
            host_with("func broken() -> i32 {\n  let value: i32 = true;\n  value\n}\n");
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let body = snapshot
            .body_diagnostics(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(
            body.iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
            "{body:?}"
        );
        let all = snapshot
            .file_diagnostics(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(all.len() >= body.len());
        assert!(all.windows(2).all(|pair| {
            (
                pair[0].range.start,
                pair[0].range.end,
                pair[0].code.as_deref(),
                pair[0].message.as_str(),
            ) <= (
                pair[1].range.start,
                pair[1].range.end,
                pair[1].code.as_deref(),
                pair[1].message.as_str(),
            )
        }));
    }

    #[test]
    #[ignore = "performance evidence, run in release"]
    fn body_query_latency_for_generated_packages() {
        for files in [1usize, 10, 100] {
            let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
            let mut ids = Vec::new();
            let mut paths = Vec::new();
            let mut first = String::new();
            for file in 0..files {
                let mut source = String::with_capacity(16 * 1024);
                for index in 0..250 {
                    source.push_str(&format!(
                        "func f{file}_{index}(value: i32) -> i32 {{\n  let next = value + 1;\n  next\n}}\n"
                    ));
                }
                let path = path(&format!("/ws/f{file}.sl"));
                ids.push(open(&mut host, &path, &source, 1));
                paths.push(path);
                if file == 0 {
                    first = source;
                }
            }
            host.set_project(project(&ids))
                .expect("the project is valid");
            let file = ids[0];
            let path = &paths[0];
            let _ = host
                .snapshot()
                .file_diagnostics(file, &CancellationToken::new())
                .expect("the warmup succeeds");
            let mut samples = Vec::new();
            for edit in 0..10 {
                let edited = format!("{first}// edit {edit}\n");
                open(&mut host, path, &edited, edit + 2);
                let started = std::time::Instant::now();
                let diagnostics = host
                    .snapshot()
                    .file_diagnostics(file, &CancellationToken::new())
                    .expect("analysis succeeds");
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
                samples.push(started.elapsed());
            }
            samples.sort_unstable();
            let p50 = samples[samples.len() / 2];
            let p95 = samples[samples.len() * 95 / 100];
            eprintln!(
                "{files} files, {} lines: p50 {p50:?}, p95 {p95:?}",
                files * 1_000
            );
        }
    }

    #[test]
    fn body_diagnostics_cover_trait_defaults_and_closures() {
        let (mut host, file, _) = host_with(
            "trait Maker {\n  func make(self: *Self) -> i32 { true }\n}\n\
             func main() -> i32 {\n  let callback = |value: i32| value;\n  callback(true)\n}\n",
        );
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let snapshot = host.snapshot();
        let body = snapshot
            .body_diagnostics(file, &CancellationToken::new())
            .expect("analysis succeeds");
        assert_eq!(
            body.iter()
                .filter(|diagnostic| diagnostic.code.as_deref() == Some("E3001"))
                .count(),
            2,
            "{body:?}"
        );
    }

    #[test]
    fn a_partial_package_keeps_the_syntactic_hover_and_omits_semantics() {
        let (mut host, file) = semantic_host();
        let missing = path("/ws/semantic_missing.sl");
        let extra = open(&mut host, &missing, "func extra() {}\n", 1);
        let mut model = project(&[file, extra]);
        model.packages[0].files[1].primary = false;
        host.set_project(model).expect("the project is valid");
        let mut batch = ChangeBatch::new();
        batch.push(Change::CloseOverlay { path: missing });
        let change = host.vfs().apply(&batch);
        host.apply_vfs_change(&change);

        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "Point"));
        assert_eq!(hover.kind, HoverKind::Struct);
        assert!(
            !hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(_))),
            "{hover:?}"
        );
        assert_eq!(host.snapshot().semantic_cache_stats().files, 0);
    }

    #[test]
    fn an_incomplete_package_has_no_body_diagnostics() {
        let (mut host, file, _) = host_with("func main() {}\n");
        let missing = path("/ws/missing.sl");
        let extra = open(&mut host, &missing, "func extra() {}\n", 1);
        host.set_project(project(&[file, extra]))
            .expect("the project is valid");
        let mut batch = ChangeBatch::new();
        batch.push(Change::CloseOverlay { path: missing });
        let change = host.vfs().apply(&batch);
        host.apply_vfs_change(&change);
        assert!(
            host.snapshot()
                .body_diagnostics(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
    }

    #[test]
    fn a_file_outside_the_project_has_no_body_diagnostics() {
        let (host, file, _) = host_with("func main() { missing(); }\n");
        assert!(
            host.snapshot()
                .body_diagnostics(file, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty()
        );
    }

    #[test]
    fn workspace_changes_create_a_revision() {
        let (mut host, _, _) = host_with("func a() {}\n");
        let before = host.revision();
        host.set_workspace(Workspace::new());
        assert_eq!(host.revision(), before + 1);
    }

    const HOVER_APP: &str = "//! Shape docs.\nmodule app;\n/// A point.\npublic struct Point {\n    /// The x coordinate.\n    public x: i32,\n}\npublic enum Shape { Circle }\npublic trait Draw {\n    /// Draws it.\n    func draw(self);\n    /// What draw returns.\n    type Output;\n}\nimpl Point {\n    /// Reads x.\n    func get(self) -> i32 { self.x }\n}\n/// Limit.\npublic const LIMIT: i32 = 3;\npublic const func doubled(value: i32) -> i32 { value * 2 }\npublic const DOUBLED: i32 = doubled(21);\npublic static mut COUNT: i32 = 0;\n@deprecated(since: \"0.2.0\", note: \"use newer\")\npublic func old() {}\nfunc hidden() {}\n";
    const HOVER_MAIN: &str = "module app::main;\nuse app::Point;\nuse app::Shape;\nuse app::Shape::Circle;\nuse app::Missing;\nfunc compute(point: Point) -> i32 { point.x }\nfunc shape() -> Shape { Shape::Circle }\n";
    const HOVER_KINDS: &str = "module kinds;\n/// A union.\npublic union Mixed { a: i32 }\n/// An alias.\npublic type Alias = i32;\n/// An opaque handle.\nextern type Handle;\nextern \"c\" {\n    /// A C function.\n    func c_func(value: i32) -> i32;\n    /// A C static.\n    static mut ERRNO: i32;\n}\n/// A macro.\npublic macro make -> item {\n    () => {}\n}\n/// An enum.\npublic enum Choice { A, B(i32) }\n@cfg(feature(\"extra\"))\npublic func gated() {}\n";

    fn hover_fixture() -> (AnalysisHost, FileId, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/hover_app.sl"), HOVER_APP, 1);
        let main = open(&mut host, &path("/ws/hover_main.sl"), HOVER_MAIN, 1);
        host.set_project(project(&[app, main]))
            .expect("the project is valid");
        (host, app, main)
    }

    fn hover_at(host: &AnalysisHost, file: FileId, text: &str, needle: &str) -> crate::Hover {
        host.snapshot()
            .hover(file, offset(text, needle), &CancellationToken::new())
            .expect("analysis succeeds")
            .unwrap_or_else(|| panic!("the subject {needle:?} hovers"))
    }

    #[test]
    fn every_declaration_kind_has_a_consistent_schema() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let kinds = open(&mut host, &path("/ws/hover_kinds.sl"), HOVER_KINDS, 1);
        host.set_project(project(&[kinds]))
            .expect("the project is valid");

        for (needle, kind) in [
            ("Mixed", crate::HoverKind::Union),
            ("Alias", crate::HoverKind::TypeAlias),
            ("Handle", crate::HoverKind::OpaqueType),
            ("c_func", crate::HoverKind::Function),
            ("ERRNO", crate::HoverKind::Static),
            ("make", crate::HoverKind::Macro),
            ("Choice", crate::HoverKind::Enum),
            ("B", crate::HoverKind::Variant),
            ("a: i32", crate::HoverKind::Field),
        ] {
            let hover = hover_at(&host, kinds, HOVER_KINDS, needle);
            assert_eq!(hover.kind, kind, "{needle}");
            assert!(
                matches!(hover.subject, crate::HoverSubject::Declaration(_)),
                "{needle}"
            );
            assert!(
                hover
                    .signature
                    .as_ref()
                    .is_some_and(|signature| !signature.text.is_empty()),
                "{needle}"
            );
            assert_eq!(
                hover.facts.first(),
                Some(&crate::HoverFact::Kind(kind)),
                "{needle}"
            );
            let mut labels = Vec::new();
            for fact in &hover.facts {
                let label = match fact {
                    crate::HoverFact::Kind(_) => "kind",
                    crate::HoverFact::Type(_) => "type",
                    crate::HoverFact::Value(_) => "value",
                    crate::HoverFact::Initializer(_) => "initializer",
                    crate::HoverFact::Mutability(_) => "mutability",
                    crate::HoverFact::BindingMode(_) => "binding-mode",
                    crate::HoverFact::Visibility(_) => "visibility",
                    crate::HoverFact::Scope(_) => "scope",
                    crate::HoverFact::ItemCount(_) => "items",
                    crate::HoverFact::Alias(_) => "alias",
                    crate::HoverFact::DefinedIn(_) => "defined-in",
                    crate::HoverFact::Source(_) => "source",
                    crate::HoverFact::Deprecated(_) => "deprecated",
                    crate::HoverFact::Attributes(_) => "attributes",
                    crate::HoverFact::Origin(_) => "origin",
                    crate::HoverFact::Generics(_) => "generics",
                    crate::HoverFact::InferredArguments(_) => "inferred-arguments",
                    crate::HoverFact::Resolution(_) => "resolution",
                    crate::HoverFact::Layout(_) => "layout",
                    crate::HoverFact::ExpandedFrom(_) => "expanded-from",
                    crate::HoverFact::SelfType(_) => "self-type",
                    crate::HoverFact::Trait(_) => "trait",
                    crate::HoverFact::Supertraits(_) => "supertraits",
                    crate::HoverFact::Dispatch(_) => "dispatch",
                    crate::HoverFact::Category(_) => "category",
                    crate::HoverFact::Output(_) => "output",
                    crate::HoverFact::Rules(_) => "rules",
                    crate::HoverFact::Matchers(_) => "matchers",
                    crate::HoverFact::MatchedRule(_) => "matched-rule",
                    crate::HoverFact::MacroForm(_) => "macro-form",
                    crate::HoverFact::MacroMode(_) => "macro-mode",
                    crate::HoverFact::MacroGrants(_) => "macro-grants",
                    crate::HoverFact::MacroBudget { .. } => "macro-budget",
                    crate::HoverFact::MacroHelpers(_) => "macro-helpers",
                    crate::HoverFact::MacroFailure(_) => "macro-failure",
                    crate::HoverFact::MacroApi(_) => "macro-api",
                    crate::HoverFact::MacroInvocation(_) => "macro-invocation",
                    crate::HoverFact::GeneratedIn(_) => "generated-in",
                };
                assert!(
                    !labels.contains(&label),
                    "duplicate fact {label} on {needle}"
                );
                labels.push(label);
            }
            assert!(labels.contains(&"source"), "{needle} has a source");
            let source = hover
                .facts
                .iter()
                .find_map(|fact| match fact {
                    crate::HoverFact::Source(value) => Some(value.as_str()),
                    _ => None,
                })
                .expect("the source fact");
            assert_eq!(source, "hover_kinds.sl", "{needle}");
        }

        let mixed = hover_at(&host, kinds, HOVER_KINDS, "Mixed");
        assert!(
            mixed
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(layout) if layout.size == 4)),
            "{mixed:?}"
        );

        let gated = hover_at(&host, kinds, HOVER_KINDS, "gated");
        let attributes = gated
            .facts
            .iter()
            .find_map(|fact| match fact {
                crate::HoverFact::Attributes(values) => Some(values),
                _ => None,
            })
            .expect("the cfg attribute is reported");
        assert_eq!(
            attributes
                .iter()
                .filter(|attribute| attribute.starts_with("cfg("))
                .count(),
            1,
            "{attributes:?}"
        );
        assert!(
            attributes
                .iter()
                .all(|attribute| !attribute.starts_with("@cfg")),
            "{attributes:?}"
        );
    }

    #[test]
    fn hover_describes_fields_methods_and_associated_types() {
        let (host, app, _) = hover_fixture();
        let field = hover_at(&host, app, HOVER_APP, "x: i32");
        assert_eq!(field.kind, HoverKind::Field);
        assert_eq!(field.headline, "app::Point::x", "{field:?}");
        assert!(
            field
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("x coordinate")),
            "{field:?}"
        );
        assert!(
            field.facts.iter().any(
                |fact| matches!(fact, crate::HoverFact::DefinedIn(owner) if owner == "app::Point")
            ),
            "{field:?}"
        );

        let method = hover_at(&host, app, HOVER_APP, "get");
        assert_eq!(method.kind, HoverKind::Method);
        assert_eq!(method.headline, "app::impl Point::get", "{method:?}");
        assert!(
            method
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.contains("func get(self: Point) -> i32")),
            "{method:?}"
        );

        let trait_method = hover_at(&host, app, HOVER_APP, "draw");
        assert_eq!(trait_method.kind, HoverKind::TraitMethod);
        assert_eq!(trait_method.headline, "app::Draw::draw", "{trait_method:?}");
        assert!(
            trait_method
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("Draws it")),
            "{trait_method:?}"
        );

        let assoc = hover_at(&host, app, HOVER_APP, "Output");
        assert_eq!(assoc.kind, HoverKind::AssociatedType);
        assert!(assoc.headline.contains("Draw::Output"), "{assoc:?}");
    }

    const ASSOC_CONST_APP: &str = "module app;\n\
        /// A bound.\n\
        public trait Limit {\n\
            /// The largest value.\n\
            const MAX: i32;\n\
            /// The smallest value.\n\
            const MIN: i32 = 0;\n\
        }\n\
        public struct Counter { public hits: i32 }\n\
        impl Limit for Counter { const MAX: i32 = 42; }\n\
        impl Counter {\n\
            const SIZE: usize = 7;\n\
            @deprecated(since: \"0.2.0\", note: \"use SIZE\")\n\
            const OLD: i32 = 1;\n\
        }\n\
        func read<T: Limit>() -> i32 { T::MAX + T::MIN }\n\
        func main() -> i32 { Counter::MAX + Counter::SIZE as i32 }\n";

    fn assoc_const_host() -> (AnalysisHost, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/assoc_consts.sl"), ASSOC_CONST_APP, 1);
        host.set_project(project(&[app]))
            .expect("the project is valid");
        (host, app)
    }

    #[test]
    fn hover_describes_associated_constants_and_their_values() {
        let (host, app) = assoc_const_host();
        let required = hover_at(&host, app, ASSOC_CONST_APP, "MAX: i32;");
        assert_eq!(required.kind, HoverKind::AssociatedConst, "{required:?}");
        assert_eq!(
            required
                .signature
                .as_ref()
                .map(|signature| signature.text.as_str()),
            Some("const MAX: i32"),
            "{required:?}"
        );
        assert!(
            required
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("largest value")),
            "{required:?}"
        );
        assert!(
            !has_value(&required),
            "a required declaration has no value: {required:?}"
        );

        let default = hover_at(&host, app, ASSOC_CONST_APP, "MIN: i32 = 0");
        assert_eq!(default.kind, HoverKind::AssociatedConst, "{default:?}");
        assert!(
            default
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "0")),
            "{default:?}"
        );
        assert!(
            !default
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Initializer(_))),
            "the value replaces the expression: {default:?}"
        );

        let defined = hover_at(&host, app, ASSOC_CONST_APP, "MAX: i32 = 42");
        assert_eq!(defined.kind, HoverKind::AssociatedConst, "{defined:?}");
        assert!(
            defined
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "42")),
            "{defined:?}"
        );

        let inherent = hover_at(&host, app, ASSOC_CONST_APP, "SIZE: usize");
        assert_eq!(inherent.kind, HoverKind::AssociatedConst, "{inherent:?}");
        assert!(
            inherent
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "7")),
            "{inherent:?}"
        );

        let deprecated = hover_at(&host, app, ASSOC_CONST_APP, "OLD: i32");
        assert!(
            deprecated
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Deprecated(_))),
            "{deprecated:?}"
        );
    }

    #[test]
    fn hover_resolves_a_constant_read_to_the_implementation_that_answers_it() {
        let (host, app) = assoc_const_host();
        let read = hover_at(&host, app, ASSOC_CONST_APP, "MAX + Counter::SIZE");
        assert_eq!(read.kind, HoverKind::AssociatedConst, "{read:?}");
        assert!(
            read.headline.contains("Counter::MAX"),
            "the read names the answering definition: {read:?}"
        );
        assert!(
            read.facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "42")),
            "{read:?}"
        );

        // A read through a parameter selects nothing, so it keeps the
        // declaration and never fabricates a value.
        let generic = hover_at(&host, app, ASSOC_CONST_APP, "MAX + T::MIN");
        assert_eq!(generic.kind, HoverKind::AssociatedConst, "{generic:?}");
        assert!(generic.headline.contains("Limit::MAX"), "{generic:?}");
        assert!(
            !has_value(&generic),
            "a projection over a parameter has no value: {generic:?}"
        );
    }

    #[test]
    fn hover_lists_associated_constants_of_traits_and_implementations() {
        let (host, app) = assoc_const_host();
        let trait_section = hover_at(&host, app, ASSOC_CONST_APP, "Limit")
            .sections
            .into_iter()
            .find(|section| section.title == crate::SectionTitle::AssociatedConstants)
            .expect("the trait lists its constants");
        let names: Vec<&str> = trait_section
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        assert!(names.iter().any(|label| label.contains("MAX")), "{names:?}");
        assert!(names.iter().any(|label| label.contains("MIN")), "{names:?}");

        let impl_section = hover_at(&host, app, ASSOC_CONST_APP, "Counter")
            .sections
            .into_iter()
            .find(|section| section.title == crate::SectionTitle::AssociatedConstants)
            .expect("the type lists its constants");
        let labels: Vec<&str> = impl_section
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        assert!(
            labels.iter().any(|label| label.contains("MAX")),
            "{labels:?}"
        );
        assert!(
            labels.iter().any(|label| label.contains("SIZE")),
            "{labels:?}"
        );
        assert!(
            labels.iter().any(|label| label.contains("MIN")),
            "the inherited default is a member too: {labels:?}"
        );
    }

    #[test]
    fn a_read_defines_the_declaration_it_names() {
        let (host, app) = assoc_const_host();
        let answered = hover_at(&host, app, ASSOC_CONST_APP, "MAX + Counter::SIZE");
        let target = answered
            .actions
            .iter()
            .find(|action| action.kind == crate::HoverActionKind::Definition)
            .expect("the read has a definition action");
        assert_eq!(
            target.range.start,
            offset(ASSOC_CONST_APP, "MAX: i32 = 42"),
            "the implementation answers the read"
        );

        let declared = hover_at(&host, app, ASSOC_CONST_APP, "MAX + T::MIN");
        let target = declared
            .actions
            .iter()
            .find(|action| action.kind == crate::HoverActionKind::Definition)
            .expect("the open read has a definition action");
        assert_eq!(
            target.range.start,
            offset(ASSOC_CONST_APP, "MAX: i32;"),
            "an open read names the declaration"
        );
    }

    #[test]
    fn definition_reaches_a_nested_constant_declaration() {
        let (host, app) = assoc_const_host();
        let snapshot = host.snapshot();
        for needle in ["MAX: i32;", "MAX: i32 = 42", "SIZE: usize"] {
            let target = snapshot
                .definition(
                    app,
                    offset(ASSOC_CONST_APP, needle),
                    &CancellationToken::new(),
                )
                .expect("analysis succeeds")
                .unwrap_or_else(|| panic!("{needle} navigates"));
            assert_eq!(target.file, app);
            assert_eq!(target.name, needle.split(':').next().expect("a name"));
            assert_eq!(target.kind, SymbolKind::Constant);
            assert_eq!(
                target.selection_range.start,
                offset(ASSOC_CONST_APP, needle)
            );
            assert_eq!(
                target.selection_range.end - target.selection_range.start,
                target.name.len() as u32
            );
        }

        // A read is not a declaration name, so the header-phase lookup has
        // nothing to answer; the hover's definition action carries the target.
        assert_eq!(
            snapshot
                .definition(
                    app,
                    offset(ASSOC_CONST_APP, "MAX + Counter::SIZE"),
                    &CancellationToken::new(),
                )
                .expect("analysis succeeds"),
            None
        );
    }

    fn has_value(hover: &crate::Hover) -> bool {
        hover
            .facts
            .iter()
            .any(|fact| matches!(fact, crate::HoverFact::Value(_)))
    }

    #[test]
    fn hover_describes_modules_and_lists_only_public_items() {
        let (host, app, _) = hover_fixture();
        let module = hover_at(&host, app, HOVER_APP, "app");
        assert_eq!(module.kind, HoverKind::Module);
        assert!(
            module
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("Shape docs")),
            "{module:?}"
        );
        assert!(
            module
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Visibility(Visibility::Internal))),
            "{module:?}"
        );
        assert!(
            module
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::ItemCount(count) if *count >= 7)),
            "{module:?}"
        );
        let section = module.sections.first().expect("public items");
        assert_eq!(section.title, crate::SectionTitle::PublicItems);
        let labels: Vec<&str> = section
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        assert!(labels.contains(&"Point"));
        assert!(labels.contains(&"Shape"));
        assert!(!labels.contains(&"hidden"));
    }

    #[test]
    fn module_hover_caps_the_public_item_list() {
        let mut text = "module capped;\n".to_owned();
        for index in 0..25 {
            text.push_str(&format!("public func item_{index}() {{}}\n"));
        }
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/hover_capped.sl"), &text, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let module = hover_at(&host, file, &text, "capped");
        let entries = &module.sections.first().expect("public items").entries;
        assert_eq!(entries.len(), 21, "{entries:?}");
        assert_eq!(entries.last().expect("the cap marker").label, "+5 more");
    }

    #[test]
    fn type_hover_caps_the_method_list() {
        let mut text = "module capped;\npublic struct Many {}\nimpl Many {\n".to_owned();
        for index in 0..25 {
            text.push_str(&format!("public func method_{index}(self: *Self) {{}}\n"));
        }
        text.push_str("}\n");
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/type_capped.sl"), &text, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let many = hover_at(&host, file, &text, "Many");
        let methods = many
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Methods)
            .expect("methods");
        assert_eq!(methods.entries.len(), 21, "{methods:?}");
        assert_eq!(
            methods.entries.last().expect("the cap marker").label,
            "+5 more"
        );
    }

    #[test]
    fn hover_distinguishes_resolved_and_unresolved_imports() {
        let (host, _, main) = hover_fixture();
        let resolved = hover_at(&host, main, HOVER_MAIN, "Point");
        assert_eq!(resolved.kind, HoverKind::Import);
        assert!(
            resolved.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Resolution(crate::Resolution::Resolved)
            )),
            "{resolved:?}"
        );
        assert!(
            resolved
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("A point")),
            "{resolved:?}"
        );

        let unresolved = hover_at(&host, main, HOVER_MAIN, "Missing");
        assert_eq!(unresolved.kind, HoverKind::Import);
        assert!(
            unresolved.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Resolution(crate::Resolution::Unresolved)
            )),
            "{unresolved:?}"
        );
        assert!(unresolved.docs.is_none());
    }

    #[test]
    fn hover_documents_keywords_primitives_operators_and_deprecation() {
        let (host, app, _) = hover_fixture();
        let keyword = hover_at(&host, app, HOVER_APP, "func");
        assert_eq!(keyword.kind, HoverKind::Keyword);
        assert!(keyword.docs.is_some());

        let primitive = hover_at(&host, app, HOVER_APP, "i32");
        assert_eq!(primitive.kind, HoverKind::LanguageConstruct);
        assert!(primitive.docs.is_some());

        let operator = hover_at(&host, app, HOVER_APP, "->");
        assert_eq!(operator.kind, HoverKind::Operator);

        let deprecated = hover_at(&host, app, HOVER_APP, "old");
        assert_eq!(deprecated.kind, HoverKind::Function);
        assert!(
            deprecated.facts.iter().any(|fact| matches!(fact, crate::HoverFact::Deprecated(value) if value.since == "0.2.0" && value.note.as_deref() == Some("use newer"))),
            "{deprecated:?}"
        );
    }

    #[test]
    fn broken_input_still_hovers_the_parsed_name() {
        let (host, file, _) = host_with("public struct Broken {\n");
        let hover = hover_at(&host, file, "public struct Broken {\n", "Broken");
        assert_eq!(hover.kind, HoverKind::Struct);
        assert!(hover.headline.contains("Broken"));
    }

    #[test]
    fn hover_reports_import_aliases_and_globs() {
        const ALIAS: &str =
            "module app::alias;\nuse app::Point as P;\nuse app::*;\nfunc f(p: P) {}\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/hover_alias_app.sl"), HOVER_APP, 1);
        let alias = open(&mut host, &path("/ws/hover_alias.sl"), ALIAS, 1);
        host.set_project(project(&[app, alias]))
            .expect("the project is valid");

        let aliased = hover_at(&host, alias, ALIAS, "P");
        assert_eq!(aliased.kind, HoverKind::Import);
        assert!(
            aliased
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Alias(alias) if alias == "P")),
            "{aliased:?}"
        );
        assert!(
            aliased.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Resolution(crate::Resolution::Resolved)
            )),
            "{aliased:?}"
        );

        let glob = hover_at(&host, alias, ALIAS, "*");
        assert_eq!(glob.kind, HoverKind::Import);
        assert!(
            glob.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Resolution(crate::Resolution::Resolved)
            )),
            "{glob:?}"
        );
        assert!(
            glob.docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("Shape docs")),
            "{glob:?}"
        );
    }

    const SEMANTIC_APP: &str = "module app;\n\
        /// A point.\n\
        public struct Point {\n\
            /// The x coordinate.\n\
            @deprecated(since: \"0.2.0\", note: \"use another field\")\n\
            public x: i32,\n\
        }\n\
        public struct Generic<T> { public value: T }\n\
        public struct Pair<A, B> { public left: A, public right: B }\n\
        public enum Kind { A, B(i32) }\n\
        public func x() -> i32 { 0 }\n\
        public trait Draw {\n\
            public func draw(self: *Self) -> i32;\n\
            public func label(self: *Self) -> i32 { 7 }\n\
        }\n\
        impl Point {\n\
            public func get(self: *Self) -> i32 { (*self).x }\n\
            public func echo<T>(self: *Self, value: T) -> T { value }\n\
        }\n\
        impl Draw for Point {\n\
            public func draw(self: *Point) -> i32 { 1 }\n\
        }\n\
        public func compute(point: *Point) -> i32 {\n\
            point.get() + point.x\n\
        }\n\
        public func generic(point: *Point) -> i32 {\n\
            point.echo(1)\n\
        }\n\
        public func concrete(point: *Point) -> i32 { point.draw() }\n\
        public func bound<T: Draw>(value: *T) -> i32 { value.draw() }\n\
        public func default_bound<T: Draw>(value: *T) -> i32 { value.label() }\n\
        public func default_concrete(point: *Point) -> i32 { point.label() }\n\
        public func dynamic(dyn_value: *dyn Draw) -> i32 { dyn_value.draw() }\n\
        public func length(text: *str) -> usize { text.len() }\n\
        public func identity<T>(value: T) -> T { value }\n\
        public func call() -> i32 { identity(1) }\n\
        public func kind() -> Kind { Kind::A }\n\
        public func generic_field(value: *Generic<i32>) -> i32 { value.value }\n\
        public func generic_pair(value: *Pair<i32, bool>) -> i32 { value.left }\n\
        public func locals(flag: bool) -> i32 {\n\
            let second: i32 = 7;\n\
            let third: i32 = 2;\n\
            let mut total: i32 = second * third;\n\
            if flag {\n\
                total = total + 1;\n\
            }\n\
            total\n\
        }\n\
        public func shadowing() -> i32 {\n\
            let shadow: i32 = 1;\n\
            {\n\
                let shadow: i32 = shadow + 1;\n\
                shadow\n\
            }\n\
        }\n\
        public func patterns(flag: bool) -> i32 {\n\
            let mut sum: i32 = 0;\n\
            for value in 0..3 {\n\
                sum = sum + value;\n\
            }\n\
            match (1, 2) {\n\
                (left, _) => sum = sum + left,\n\
            }\n\
            if flag {\n\
                return sum;\n\
            }\n\
            sum\n\
        }\n\
        public func capture() -> i32 {\n\
            let base: i32 = 10;\n\
            let by_ref = |value: i32| value + base;\n\
            by_ref(1)\n\
        }\n\
        public func indexing(values: *[i32]) -> i32 { values[ 1] }\n\
        public func cast() -> i64 { 1 as i64 }\n\
        public func values() -> i32 {\n\
            let small: u8 = 255u8;\n\
            let ratio: f64 = 1.5f64;\n\
            let text: *str = \"hi\";\n\
            let letter: char = 'a';\n\
            let flag: bool = true;\n\
            0\n\
        }\n\
        public func unicode() -> i32 {\n\
            // 🦀 café before the cursor\n\
            let wide: i32 = 3;\n\
            wide + 4\n\
        }";

    fn semantic_host() -> (AnalysisHost, FileId) {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let app = open(&mut host, &path("/ws/semantic.sl"), SEMANTIC_APP, 1);
        host.set_project(project(&[app]))
            .expect("the project is valid");
        (host, app)
    }

    fn hover_at_offset(host: &AnalysisHost, file: FileId, offset: u32) -> crate::Hover {
        host.snapshot()
            .hover(file, offset, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the subject hovers")
    }

    #[test]
    fn a_field_access_resolves_the_field_not_a_same_named_function() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        assert_eq!(hover.kind, HoverKind::Field);
        assert!(hover.headline.ends_with("Point::x"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "i32")),
            "{hover:?}"
        );
        assert!(
            hover
                .docs
                .as_ref()
                .is_some_and(|docs| docs.markdown.contains("x coordinate")),
            "{hover:?}"
        );
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Deprecated(value) if value.since == "0.2.0"
            )),
            "{hover:?}"
        );
    }

    #[test]
    fn a_method_access_resolves_the_impl_method_and_receiver() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.get") + 6);
        assert_eq!(hover.kind, HoverKind::Method);
        assert!(hover.headline.contains("impl Point::get"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "*Point")),
            "{hover:?}"
        );
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Origin(crate::Origin::Workspace))),
            "{hover:?}"
        );
    }

    #[test]
    fn trait_impls_defaults_bounds_and_dynamic_calls_resolve() {
        let (host, file) = semantic_host();
        let implementation = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.draw()") + 6);
        assert_eq!(implementation.kind, HoverKind::Method);
        assert!(
            implementation.headline.contains("Point::draw"),
            "{implementation:?}"
        );
        assert!(
            implementation
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Origin(crate::Origin::Workspace))),
            "{implementation:?}"
        );

        let bound = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.draw()") + 6);
        assert_eq!(bound.kind, HoverKind::TraitMethod);
        assert!(bound.headline.contains("Draw::draw"), "{bound:?}");

        let default = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.label()") + 6);
        assert_eq!(default.kind, HoverKind::TraitMethod);
        assert!(default.headline.contains("Draw::label"), "{default:?}");

        let dynamic = hover_at_offset(&host, file, offset(SEMANTIC_APP, "dyn_value.draw()") + 10);
        assert_eq!(dynamic.kind, HoverKind::TraitMethod);
        assert!(dynamic.headline.contains("Draw::draw"), "{dynamic:?}");
    }

    #[test]
    fn an_intrinsic_call_reports_the_intrinsic_origin() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "text.len()") + 5);
        assert_eq!(hover.kind, HoverKind::Method);
        assert_eq!(hover.headline, "len");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Origin(crate::Origin::Intrinsic))),
            "{hover:?}"
        );
        assert!(
            hover
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.contains("func len(")),
            "{hover:?}"
        );
    }

    #[test]
    fn a_generic_call_reports_the_inferred_arguments() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "identity(1)"));
        assert_eq!(hover.kind, HoverKind::Function);
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::InferredArguments(arguments) if arguments == &["i32"]
            )),
            "{hover:?}"
        );
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Generics(values) if values == &["T"])),
            "{hover:?}"
        );
        assert!(
            hover
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.contains("identity<T>")),
            "{hover:?}"
        );

        let bound = hover_at_offset(&host, file, offset(SEMANTIC_APP, "func bound") + 5);
        assert_eq!(bound.kind, HoverKind::Function);
        assert!(
            bound.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Generics(values) if values == &["T: Draw"]
            )),
            "{bound:?}"
        );
    }

    #[test]
    fn const_generic_parameters_hover_and_navigate() {
        const SOURCE: &str = "struct Buffer<const N: usize> { data: [u8; N] }\nfunc read<const N: usize>(buffer: Buffer<N>) -> usize { N }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/main.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let declaration = host
            .snapshot()
            .hover(
                file,
                offset(SOURCE, "Buffer<const"),
                &CancellationToken::new(),
            )
            .expect("analysis succeeds")
            .unwrap_or_else(|| panic!("the struct hovers"));
        assert_eq!(declaration.kind, HoverKind::Struct);
        assert!(
            declaration
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.contains("const N: usize")),
            "{declaration:?}"
        );
        assert!(
            declaration.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Generics(values) if values == &["const N: usize"]
            )),
            "{declaration:?}"
        );

        let use_offset = offset(SOURCE, "data: [u8; N]") + "data: [u8; ".len() as u32;
        let parameter = host
            .snapshot()
            .hover(file, use_offset, &CancellationToken::new())
            .expect("analysis succeeds")
            .unwrap_or_else(|| panic!("the const parameter use hovers at {use_offset}"));
        assert_eq!(parameter.kind, HoverKind::ConstParameter);
        assert_eq!(parameter.headline, "N");
        assert!(
            parameter
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text == "const N: usize"),
            "{parameter:?}"
        );
        assert!(
            parameter.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Type(ty) if ty == "usize"
            )),
            "{parameter:?}"
        );
        let target = host
            .snapshot()
            .definition(file, use_offset, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the const parameter resolves");
        assert_eq!(target.file, file);
        assert_eq!(target.name, "N");
        assert_eq!(target.kind, SymbolKind::Constant);
        let declared = offset(SOURCE, "N: usize");
        assert_eq!(
            target.selection_range,
            TextRange::new(declared, declared + 1)
        );
    }

    #[test]
    fn a_generic_method_call_reports_the_concrete_receiver_and_substitutions() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.echo(1)") + 6);
        assert_eq!(hover.kind, HoverKind::Method);
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Type(ty) if ty == "*Point"
            )),
            "{hover:?}"
        );
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::InferredArguments(arguments) if arguments == &["i32"]
            )),
            "{hover:?}"
        );
    }

    #[test]
    fn a_type_hover_lists_fields_methods_traits_and_layout() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "Point"));
        assert_eq!(hover.kind, HoverKind::Struct);
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Layout(layout) if layout.size == 4 && layout.align == 4
            )),
            "{hover:?}"
        );
        let titles: Vec<crate::SectionTitle> =
            hover.sections.iter().map(|section| section.title).collect();
        assert!(titles.contains(&crate::SectionTitle::Fields), "{titles:?}");
        assert!(titles.contains(&crate::SectionTitle::Methods), "{titles:?}");
        assert!(
            titles.contains(&crate::SectionTitle::TraitImplementations),
            "{titles:?}"
        );
        let methods = hover
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Methods)
            .expect("methods");
        assert!(
            methods
                .entries
                .iter()
                .any(|entry| entry.label.contains("echo")),
            "{methods:?}"
        );
    }

    #[test]
    fn a_field_of_a_generic_aggregate_uses_the_concrete_type() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.value") + 6);
        assert_eq!(hover.kind, HoverKind::Field);
        assert!(hover.headline.contains("Generic<i32>::value"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "i32")),
            "{hover:?}"
        );
    }

    #[test]
    fn a_field_of_a_two_argument_generic_aggregate_uses_the_concrete_type() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.left") + 6);
        assert_eq!(hover.kind, HoverKind::Field);
        assert!(
            hover.headline.contains("Pair<i32, bool>::left"),
            "{hover:?}"
        );
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "i32")),
            "{hover:?}"
        );
    }

    #[test]
    fn a_generic_type_has_no_layout_and_a_variant_path_hovers_the_variant() {
        let (host, file) = semantic_host();
        let generic = hover_at_offset(&host, file, offset(SEMANTIC_APP, "Generic"));
        assert_eq!(generic.kind, HoverKind::Struct);
        assert!(
            !generic
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(_))),
            "{generic:?}"
        );

        let variant = hover_at_offset(&host, file, offset(SEMANTIC_APP, "Kind::A") + 6);
        assert_eq!(variant.kind, HoverKind::Variant);
        assert!(variant.headline.contains("Kind::A"), "{variant:?}");
    }

    #[test]
    fn an_unrelated_edit_keeps_the_visible_field_hover() {
        let (mut host, file) = semantic_host();
        let before = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        let edited = SEMANTIC_APP.replace(
            "public func x() -> i32 { 0 }",
            "public func x() -> i32 { 1 }",
        );
        open(&mut host, &path("/ws/semantic.sl"), &edited, 2);
        let after = hover_at_offset(&host, file, offset(&edited, "point.x") + 6);
        assert_eq!(before.kind, after.kind);
        assert_eq!(before.headline, after.headline);
        assert_eq!(before.docs, after.docs);
        assert!(
            after
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "i32")),
            "{after:?}"
        );
    }

    #[test]
    fn an_edit_rebuilds_the_semantic_snapshot() {
        let (mut host, file) = semantic_host();
        let before = hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        assert!(
            before
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "i32"))
        );
        let edited = SEMANTIC_APP.replace("public x: i32", "public x: u64");
        open(&mut host, &path("/ws/semantic.sl"), &edited, 2);
        let after = hover_at_offset(&host, file, offset(&edited, "point.x") + 6);
        assert!(
            after
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "u64")),
            "{after:?}"
        );
    }

    #[test]
    fn editing_one_file_keeps_another_files_syntax_views() {
        let (mut host, first) = semantic_host();
        let second = open(
            &mut host,
            &path("/ws/second.sl"),
            "public func second() { let value = 2; value }\n",
            1,
        );
        {
            let snapshot = host.snapshot();
            let db = snapshot.database();
            host.cache.locals(db, first).expect("locals for first");
            host.cache
                .declarations(db, first)
                .expect("declarations for first");
            host.cache.locals(db, second).expect("locals for second");
            host.cache
                .declarations(db, second)
                .expect("declarations for second");
        }
        let (locals_before, declarations_before) = host.cache.stats();
        assert_eq!(locals_before.builds, 2, "{locals_before:?}");
        assert_eq!(declarations_before.builds, 2, "{declarations_before:?}");

        open(
            &mut host,
            &path("/ws/semantic.sl"),
            &SEMANTIC_APP.replace("7", "8"),
            2,
        );
        {
            let snapshot = host.snapshot();
            let db = snapshot.database();
            let second_locals = host
                .cache
                .locals(db, second)
                .expect("locals for the untouched file");
            let second_declarations = host
                .cache
                .declarations(db, second)
                .expect("declarations for the untouched file");
            let _ = (second_locals, second_declarations);
            let (locals_after, declarations_after) = host.cache.stats();
            assert_eq!(
                locals_after.builds, locals_before.builds,
                "the untouched file reuses its local scopes: {locals_after:?}"
            );
            assert_eq!(
                declarations_after.builds, declarations_before.builds,
                "the untouched file reuses its declaration index: {declarations_after:?}"
            );
            let _ = host.cache.locals(db, first).expect("locals rebuild");
            let _ = host
                .cache
                .declarations(db, first)
                .expect("declarations rebuild");
            let (locals_rebuilt, declarations_rebuilt) = host.cache.stats();
            assert_eq!(locals_rebuilt.builds, locals_after.builds + 1);
            assert_eq!(declarations_rebuilt.builds, declarations_after.builds + 1);
        }
    }

    #[test]
    fn the_semantic_cache_stamps_entries_across_revisions() {
        let (mut host, file) = semantic_host();
        let snapshot = host.snapshot();
        assert_eq!(snapshot.semantic_cache_stats().hits, 0);
        drop(snapshot);
        hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        let first = host.snapshot().semantic_cache_stats();
        assert!(first.files > 0, "{first:?}");
        assert!(first.bytes > 0, "{first:?}");
        hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        let second = host.snapshot().semantic_cache_stats();
        assert!(second.hits >= 1, "{second:?}");
        open(
            &mut host,
            &path("/ws/semantic.sl"),
            &SEMANTIC_APP.replace("7", "8"),
            2,
        );
        let fresh = host.snapshot().semantic_cache_stats();
        assert_eq!(fresh.files, second.files, "{fresh:?}");
        assert_eq!(fresh.hits, second.hits, "{fresh:?}");
        hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        let rebuilt = host.snapshot().semantic_cache_stats();
        assert!(rebuilt.builds > fresh.builds, "{rebuilt:?}");
        assert!(
            rebuilt.files > fresh.files,
            "the changed stamp builds a new entry: {rebuilt:?}"
        );
        let hits_after_rebuild = rebuilt.hits;
        hover_at_offset(&host, file, offset(SEMANTIC_APP, "point.x") + 6);
        let cached = host.snapshot().semantic_cache_stats();
        assert!(
            cached.hits > hits_after_rebuild,
            "the new stamp caches: {cached:?}"
        );
    }

    #[test]
    fn a_cancelled_hover_returns_no_partial_model() {
        let (host, file) = semantic_host();
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            host.snapshot()
                .hover(file, offset(SEMANTIC_APP, "point.x") + 6, &token),
            Err(Cancelled::Requested)
        );
    }

    #[test]
    fn a_revision_storm_keeps_the_cache_bounded_and_never_serves_stale_facts() {
        let (mut host, file) = semantic_host();
        for revision in 0..50u32 {
            let ty = if revision % 2 == 0 { "u64" } else { "i32" };
            let source = SEMANTIC_APP.replace("public x: i32", &format!("public x: {ty}"));
            open(
                &mut host,
                &path("/ws/semantic.sl"),
                &source,
                2 + revision as i32,
            );
            let hover = hover_at_offset(&host, file, offset(&source, "point.x") + 6);
            assert!(
                hover
                    .facts
                    .iter()
                    .any(|fact| matches!(fact, crate::HoverFact::Type(value) if value == ty)),
                "{revision}: {hover:?}"
            );
            let stats = host.snapshot().semantic_cache_stats();
            assert!(stats.files <= 16, "{revision}: {stats:?}");
            assert!(stats.packages <= 8, "{revision}: {stats:?}");
            assert!(stats.bytes > 0, "{revision}: {stats:?}");
        }
    }

    fn has_type(hover: &crate::Hover, expected: &str) -> bool {
        hover
            .facts
            .iter()
            .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == expected))
    }

    fn initializer(hover: &crate::Hover) -> Option<&str> {
        hover.facts.iter().find_map(|fact| match fact {
            crate::HoverFact::Initializer(value) => Some(value.as_str()),
            _ => None,
        })
    }

    #[test]
    fn a_local_use_hovers_its_type_initializer_and_scope() {
        let (host, file) = semantic_host();
        let start = offset(SEMANTIC_APP, "second * third");
        let hover = hover_at_offset(&host, file, start);
        assert_eq!(hover.kind, HoverKind::Local);
        assert_eq!(hover.headline, "second");
        assert_eq!(hover.range, TextRange::new(start, start + 6));
        assert!(has_type(&hover, "i32"), "{hover:?}");
        assert_eq!(initializer(&hover), Some("7"));
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Scope(scope) if scope == "locals")),
            "{hover:?}"
        );
        assert!(
            hover.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Mutability(crate::Mutability::Immutable)
            )),
            "{hover:?}"
        );
    }

    #[test]
    fn an_operator_hovers_the_smallest_expression() {
        let (host, file) = semantic_host();
        let start = offset(SEMANTIC_APP, "second * third");
        let hover = hover_at_offset(&host, file, start + 7);
        assert_eq!(hover.kind, HoverKind::Expression);
        assert_eq!(hover.headline, "binary expression *");
        assert_eq!(hover.range, TextRange::new(start, start + 14));
        assert!(has_type(&hover, "i32"), "{hover:?}");
    }

    #[test]
    fn a_parameter_hovers_its_declared_type_and_function_scope() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "flag: bool"));
        assert_eq!(hover.kind, HoverKind::Parameter);
        assert_eq!(hover.headline, "flag");
        assert!(has_type(&hover, "bool"), "{hover:?}");
        assert!(initializer(&hover).is_none(), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Scope(scope) if scope == "locals")),
            "{hover:?}"
        );
    }

    #[test]
    fn an_initializer_use_resolves_the_outer_binding() {
        let (host, file) = semantic_host();
        let outer = hover_at_offset(&host, file, offset(SEMANTIC_APP, "shadow + 1"));
        assert_eq!(outer.kind, HoverKind::Local);
        assert_eq!(outer.headline, "shadow");
        assert_eq!(initializer(&outer), Some("1"));
        assert!(has_type(&outer, "i32"), "{outer:?}");
    }

    #[test]
    fn a_use_after_the_inner_binding_resolves_the_shadowing_local() {
        let (host, file) = semantic_host();
        let start = offset(SEMANTIC_APP, "shadow + 1;\nshadow");
        let inner = start + "shadow + 1;\n".len() as u32;
        let hover = hover_at_offset(&host, file, inner);
        assert_eq!(hover.kind, HoverKind::Local);
        assert_eq!(hover.headline, "shadow");
        assert_eq!(initializer(&hover), Some("shadow + 1"));
        assert_eq!(hover.range, TextRange::new(inner, inner + 6));
    }

    #[test]
    fn a_match_binding_hovers_its_pattern_type() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "(left, _)") + 1);
        assert_eq!(hover.kind, HoverKind::Local);
        assert_eq!(hover.headline, "left");
        assert!(has_type(&hover, "i32"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Scope(scope) if scope == "patterns")),
            "{hover:?}"
        );
    }

    #[test]
    fn a_loop_binding_hovers_its_element_type() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "sum + value") + 6);
        assert_eq!(hover.kind, HoverKind::Local);
        assert_eq!(hover.headline, "value");
        assert!(has_type(&hover, "i32"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Scope(scope) if scope == "patterns")),
            "{hover:?}"
        );
    }

    #[test]
    fn a_closure_capture_hovers_its_storage() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value + base") + 8);
        assert_eq!(hover.kind, HoverKind::Capture);
        assert_eq!(hover.headline, "base (captured by shared borrow)");
        assert!(has_type(&hover, "i32"), "{hover:?}");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Scope(scope) if scope == "capture")),
            "{hover:?}"
        );
    }

    #[test]
    fn an_index_expression_shows_the_element_type() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "values[ 1]") + 7);
        assert_eq!(hover.kind, HoverKind::Expression);
        assert_eq!(hover.headline, "index expression");
        assert!(has_type(&hover, "i32"), "{hover:?}");
    }

    #[test]
    fn a_cast_shows_the_source_and_target_types() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "1 as i64") + 1);
        assert_eq!(hover.kind, HoverKind::Expression);
        assert_eq!(hover.headline, "cast from i32 to i64");
        assert!(has_type(&hover, "i64"), "{hover:?}");
    }

    #[test]
    fn a_conditional_and_a_block_hover_as_expressions() {
        let (host, file) = semantic_host();
        let conditional = hover_at_offset(&host, file, offset(SEMANTIC_APP, "if flag {") + 2);
        assert_eq!(conditional.kind, HoverKind::Expression);
        assert_eq!(conditional.headline, "conditional expression");

        let block = hover_at_offset(&host, file, offset(SEMANTIC_APP, "= 1;\n{\n") + 6);
        assert_eq!(block.kind, HoverKind::Expression);
        assert_eq!(block.headline, "block expression");
    }

    #[test]
    fn a_return_statement_hovers_as_its_category() {
        let (host, file) = semantic_host();
        let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, "return sum") + 6);
        assert_eq!(hover.kind, HoverKind::Expression);
        assert_eq!(hover.headline, "return statement");
    }

    #[test]
    fn literals_hover_their_type_suffix_and_value() {
        let (host, file) = semantic_host();
        let cases = [
            ("255u8", "u8", "255u8"),
            ("1.5f64", "f64", "1.5f64"),
            ("\"hi\"", "*str", "\"hi\""),
            ("'a'", "char", "'a'"),
            ("true", "bool", "true"),
        ];
        for (needle, ty, value) in cases {
            let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, needle));
            assert_eq!(hover.kind, HoverKind::Literal, "{needle}: {hover:?}");
            assert_eq!(hover.headline, needle, "{hover:?}");
            assert!(has_type(&hover, ty), "{needle}: {hover:?}");
            assert!(
                hover
                    .facts
                    .iter()
                    .any(|fact| matches!(fact, crate::HoverFact::Value(found) if found == value)),
                "{needle}: {hover:?}"
            );
        }
    }

    #[test]
    fn utf8_text_before_the_cursor_keeps_the_local_range() {
        let (host, file) = semantic_host();
        let start = offset(SEMANTIC_APP, "3;\nwide") + 3;
        let hover = hover_at_offset(&host, file, start);
        assert_eq!(hover.kind, HoverKind::Local);
        assert_eq!(hover.headline, "wide");
        assert_eq!(hover.range, TextRange::new(start, start + 4));
        assert!(has_type(&hover, "i32"), "{hover:?}");

        let expression_start = offset(SEMANTIC_APP, "wide + 4");
        let expression = hover_at_offset(&host, file, expression_start + 5);
        assert_eq!(expression.kind, HoverKind::Expression);
        assert_eq!(expression.headline, "binary expression +");
        assert_eq!(
            expression.range,
            TextRange::new(expression_start, expression_start + 8)
        );
        assert!(has_type(&expression, "i32"), "{expression:?}");
    }

    const BROKEN_BODY: &str = "module broken;\npublic func broken() -> i32 { 1 + }\n";

    #[test]
    fn an_incomplete_binary_expression_keeps_the_operator_subject() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/broken.sl"), BROKEN_BODY, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let hover = hover_at_offset(&host, file, offset(BROKEN_BODY, "1 + }") + 2);
        assert_eq!(hover.kind, HoverKind::Expression);
        assert_eq!(hover.headline, "binary expression +");
        assert!(
            !hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty.contains("error"))),
            "{hover:?}"
        );
    }

    #[test]
    fn constants_show_proven_values_and_mutable_statics_do_not() {
        let (host, app, _) = hover_fixture();
        let limit = hover_at(&host, app, HOVER_APP, "LIMIT");
        assert_eq!(limit.kind, HoverKind::Const);
        assert!(
            limit
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text == "public const LIMIT: i32"),
            "{limit:?}"
        );
        assert!(has_type(&limit, "i32"), "{limit:?}");
        assert!(
            limit
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "3")),
            "{limit:?}"
        );
        assert!(
            !limit
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Initializer(_))),
            "{limit:?}"
        );

        let doubled = hover_at(&host, app, HOVER_APP, "DOUBLED");
        assert_eq!(doubled.kind, HoverKind::Const);
        assert!(
            doubled
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "42")),
            "{doubled:?}"
        );

        let count = hover_at(&host, app, HOVER_APP, "COUNT");
        assert_eq!(count.kind, HoverKind::Static);
        assert!(
            count
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text == "public static mut COUNT: i32"),
            "{count:?}"
        );
        assert!(
            !count
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(_))),
            "{count:?}"
        );
        assert!(
            count.facts.iter().any(|fact| matches!(
                fact,
                crate::HoverFact::Initializer(value) if value == "0"
            )),
            "{count:?}"
        );
    }

    #[test]
    fn macro_declarations_and_calls_show_rules_and_expansions() {
        const SOURCE: &str = "module macros;\n/// Doubles a value.\npublic macro doubled -> expr {\n    ($value:expr) => $value + $value;\n    () => 0;\n}\nfunc main() -> i32 { doubled!(21) }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/macros.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let declaration = hover_at(&host, file, SOURCE, "doubled");
        assert_eq!(declaration.kind, HoverKind::Macro);
        assert_eq!(
            declaration.docs.as_ref().map(|docs| docs.markdown.as_str()),
            Some("Doubles a value.")
        );
        assert!(
            declaration.facts.iter().any(
                |fact| matches!(fact, crate::HoverFact::Category(category) if category == "declarative")
            ),
            "{declaration:?}"
        );
        assert!(
            declaration
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Output(output) if output == "expr")),
            "{declaration:?}"
        );
        assert!(
            declaration
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Rules(2))),
            "{declaration:?}"
        );
        let rules = declaration
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Rules)
            .expect("the rule section");
        assert_eq!(rules.entries.len(), 2, "{declaration:?}");
        assert!(rules.entries[0].label.contains("($value:expr)"));
        assert!(
            declaration
                .actions
                .iter()
                .any(|action| action.kind == crate::HoverActionKind::Definition),
            "{declaration:?}"
        );

        let call_offset = u32::try_from(SOURCE.rfind("doubled!").expect("the call"))
            .expect("the source is small");
        let call = hover_at_offset(&host, file, call_offset + 1);
        assert_eq!(call.kind, HoverKind::Macro);
        assert_eq!(call.subject, crate::HoverSubject::MacroCall);
        assert_eq!(call.range.start, call_offset);
        assert!(
            call.facts.iter().any(
                |fact| matches!(fact, crate::HoverFact::MatchedRule(rule) if rule.contains("rule 0") && rule.contains("$value + $value"))
            ),
            "{call:?}"
        );
        assert!(
            call.actions
                .iter()
                .any(|action| action.kind == crate::HoverActionKind::Definition),
            "{call:?}"
        );
    }

    #[test]
    fn nested_macro_calls_show_the_expansion_chain_and_original_range() {
        const SOURCE: &str = "module nested;\nmacro inner -> expr { () => 1; }\nmacro outer -> expr { () => inner!() }\nfunc main() -> i32 { outer!() }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/nested.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let call_offset = u32::try_from(SOURCE.find("inner!(").expect("the nested call"))
            .expect("the source is small");
        let call = hover_at_offset(&host, file, call_offset + 1);
        assert_eq!(call.subject, crate::HoverSubject::MacroCall);
        assert_eq!(call.range.start, call_offset);
        let expanded = call
            .facts
            .iter()
            .find_map(|fact| match fact {
                crate::HoverFact::ExpandedFrom(expansion) => Some(expansion),
                _ => None,
            })
            .expect("the expansion chain");
        assert_eq!(expanded.macro_name, "inner");
        assert!(expanded.call.contains("inner!"));
        assert_eq!(expanded.chain, vec!["outer", "inner"]);
    }

    #[test]
    fn a_generated_call_does_not_become_a_source_declaration() {
        const SOURCE: &str = "module generated;\nmacro make -> item {\n    () => { func generated() -> i32 { 1 } }\n}\nmake!();\nfunc main() -> i32 { generated() }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/generated.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let call_offset =
            u32::try_from(SOURCE.find("make!").expect("the call")).expect("the source is small");
        let call = hover_at_offset(&host, file, call_offset + 1);
        assert_eq!(call.subject, crate::HoverSubject::MacroCall);
        assert!(
            call.facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Output(output) if output == "item")),
            "{call:?}"
        );

        let generated = u32::try_from(SOURCE.rfind("generated()").expect("the use"))
            .expect("the source is small");
        let hover = host
            .snapshot()
            .hover(file, generated, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(
            hover.is_none_or(|hover| !matches!(hover.subject, crate::HoverSubject::Declaration(_))),
            "generated code must not resolve through the source map"
        );
    }

    #[test]
    fn type_declarations_offer_definition_actions() {
        let (host, app, _) = hover_fixture();
        let point = hover_at(&host, app, HOVER_APP, "Point");
        let kinds: Vec<crate::HoverActionKind> =
            point.actions.iter().map(|action| action.kind).collect();
        assert_eq!(
            kinds,
            vec![
                crate::HoverActionKind::Definition,
                crate::HoverActionKind::TypeDefinition
            ]
        );
        assert!(
            point
                .actions
                .iter()
                .all(|action| action.file == Some(app) && !action.range.is_empty()),
            "{point:?}"
        );
    }

    #[test]
    fn dependency_and_stdlib_imports_keep_their_origin_and_modules() {
        const DEPENDENCY: &str = "module util;\n/// A dependency point.\npublic struct Point { public x: i32 }\npublic macro make -> item { () => {} }\n";
        const MAIN: &str = "module app;\nuse dep::util;\nuse dep::util::Point;\nfunc main(point: Point) -> i32 { point.x }\n";

        for (stdlib, expected) in [
            (false, crate::Origin::Dependency),
            (true, crate::Origin::Stdlib),
        ] {
            let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
            let dependency = open(&mut host, &path("/ws/dep.sl"), DEPENDENCY, 1);
            let main = open(&mut host, &path("/ws/app.sl"), MAIN, 1);
            host.set_project(project_with_dependency(dependency, main, stdlib))
                .expect("the project is valid");

            let point = hover_at(&host, main, MAIN, "Point");
            assert_eq!(point.kind, HoverKind::Import);
            assert!(
                point.facts.iter().any(|fact| matches!(
                    fact,
                    crate::HoverFact::Origin(origin) if *origin == expected
                )),
                "{point:?}"
            );
            assert_eq!(
                point.docs.as_ref().map(|docs| docs.markdown.as_str()),
                Some("A dependency point.")
            );
            assert!(
                point.facts.iter().any(
                    |fact| matches!(fact, crate::HoverFact::Source(source) if source == "dep.sl")
                ),
                "{point:?}"
            );

            let declaration = hover_at(&host, dependency, DEPENDENCY, "Point");
            assert_eq!(declaration.kind, HoverKind::Struct);
            assert!(
                declaration
                    .signature
                    .as_ref()
                    .is_some_and(|signature| signature.text == "public struct Point"),
                "{declaration:?}"
            );
            assert!(
                declaration.facts.iter().any(|fact| matches!(
                    fact,
                    crate::HoverFact::Origin(origin) if *origin == expected
                )),
                "{declaration:?}"
            );
            let fields = declaration
                .sections
                .iter()
                .find(|section| section.title == crate::SectionTitle::Fields)
                .expect("the dependency fields");
            assert!(
                fields.entries.iter().any(|entry| entry.label.contains("x")),
                "{declaration:?}"
            );

            let module = hover_at(&host, main, MAIN, "util");
            assert_eq!(module.kind, HoverKind::Import);
            let public = module
                .sections
                .iter()
                .find(|section| section.title == crate::SectionTitle::PublicItems)
                .expect("the public items section");
            assert!(
                public.entries.iter().any(|entry| entry.label == "Point"),
                "{module:?}"
            );
            assert!(
                public.entries.iter().any(|entry| entry.label == "make"),
                "{module:?}"
            );
        }
    }

    #[test]
    fn a_failed_constant_evaluation_shows_no_value() {
        const SOURCE: &str = "module broken;\nconst BROKEN: i32 = 1 / 0;\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/broken_const.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let hover = hover_at(&host, file, SOURCE, "BROKEN");
        assert_eq!(hover.kind, HoverKind::Const);
        assert!(has_type(&hover, "i32"), "{hover:?}");
        assert!(
            !hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(_))),
            "{hover:?}"
        );
    }

    #[test]
    fn aggregate_values_are_capped() {
        const SOURCE: &str =
            "module values;\nconst MANY: [i32; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/value_cap.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let hover = hover_at(&host, file, SOURCE, "MANY");
        let value = hover
            .facts
            .iter()
            .find_map(|fact| match fact {
                crate::HoverFact::Value(value) => Some(value),
                _ => None,
            })
            .expect("the array value");
        assert_eq!(value, "[0, 1, 2, 3, 4, 5, 6, 7, …]");
    }

    #[test]
    fn pointer_values_render_their_type_not_an_address() {
        const SOURCE: &str =
            "module pointers;\nstatic LIMIT: i32 = 4;\nconst POINTER: *i32 = &LIMIT;\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/pointer_value.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let hover = hover_at(&host, file, SOURCE, "POINTER");
        assert!(
            hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Value(value) if value == "*i32")),
            "{hover:?}"
        );
    }

    #[test]
    fn concrete_generic_instantiations_show_layout() {
        let (host, file) = semantic_host();
        let pair = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.left") + 6);
        assert_eq!(pair.kind, HoverKind::Field);
        assert!(
            pair.facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(layout) if layout.size == 8 && layout.align == 4)),
            "{pair:?}"
        );

        let single = hover_at_offset(&host, file, offset(SEMANTIC_APP, "value.value") + 6);
        assert_eq!(single.kind, HoverKind::Field);
        assert!(
            single
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(layout) if layout.size == 4)),
            "{single:?}"
        );

        let local = hover_at_offset(&host, file, offset(SEMANTIC_APP, "let third") + 4);
        assert!(
            local
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Layout(layout) if layout.size == 4)),
            "{local:?}"
        );
    }

    const TRAITS_APP: &str = "module traits;\n\
        public trait Base { public func base(self: *Self) -> i32; }\n\
        public trait Draw: Base {\n\
            public func draw(self: *Self) -> i32;\n\
            public func label(self: *Self) -> i32 { 7 }\n\
            public type Output;\n\
        }";

    #[test]
    fn a_trait_separates_required_and_default_methods_and_lists_supertraits() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/traits.sl"), TRAITS_APP, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let hover = hover_at(&host, file, TRAITS_APP, "Draw");
        assert_eq!(hover.kind, HoverKind::Trait);
        assert!(
            hover.facts.iter().any(
                |fact| matches!(fact, crate::HoverFact::Supertraits(values) if values == &["Base"])
            ),
            "{hover:?}"
        );
        let required = hover
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::RequiredMethods)
            .expect("required methods");
        assert!(
            required
                .entries
                .iter()
                .any(|entry| entry.label.contains("draw"))
        );
        assert!(
            !required
                .entries
                .iter()
                .any(|entry| entry.label.contains("label"))
        );
        let defaults = hover
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::DefaultMethods)
            .expect("default methods");
        assert!(
            defaults
                .entries
                .iter()
                .any(|entry| entry.label.contains("label"))
        );
        assert!(hover.sections.iter().any(|section| {
            section.title == crate::SectionTitle::AssociatedTypes
                && section
                    .entries
                    .iter()
                    .any(|entry| entry.label.contains("Output"))
        }));
    }

    const IMPLS_APP: &str = "module impls;\n\
        public trait Draw {\n\
            public func draw(self: *Self) -> i32;\n\
            public type Output;\n\
        }\n\
        public struct Point { public x: i32 }\n\
        impl Draw for Point {\n\
            public func draw(self: *Point) -> i32 { 0 }\n\
            public type Output = i32;\n\
        }\n\
        impl Point {\n\
            public func get(self: *Self) -> i32 { 0 }\n\
        }";

    #[test]
    fn an_impl_shows_its_trait_self_type_and_members() {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/impls.sl"), IMPLS_APP, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let trait_impl = hover_at_offset(&host, file, offset(IMPLS_APP, "impl Draw for Point") + 1);
        assert_eq!(trait_impl.kind, HoverKind::Impl);
        assert!(
            trait_impl
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::SelfType(value) if value == "Point")),
            "{trait_impl:?}"
        );
        assert!(
            trait_impl
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Trait(value) if value == "Draw")),
            "{trait_impl:?}"
        );
        assert!(
            trait_impl.sections.iter().any(|section| {
                section.title == crate::SectionTitle::Methods
                    && section
                        .entries
                        .iter()
                        .any(|entry| entry.label.contains("draw"))
            }),
            "{trait_impl:?}"
        );
        assert!(
            trait_impl.sections.iter().any(|section| {
                section.title == crate::SectionTitle::AssociatedTypes
                    && section
                        .entries
                        .iter()
                        .any(|entry| entry.label.contains("Output"))
            }),
            "{trait_impl:?}"
        );

        let inherent = hover_at_offset(&host, file, offset(IMPLS_APP, "impl Point") + 1);
        assert_eq!(inherent.kind, HoverKind::Impl);
        assert!(
            !inherent
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Trait(_))),
            "{inherent:?}"
        );
        assert!(inherent.sections.iter().any(|section| {
            section.title == crate::SectionTitle::Methods
                && section
                    .entries
                    .iter()
                    .any(|entry| entry.label.contains("get"))
        }));
    }

    #[test]
    fn method_dispatch_is_classified() {
        let (host, file) = semantic_host();
        let dispatch = |needle: &str, shift: u32| {
            let hover = hover_at_offset(&host, file, offset(SEMANTIC_APP, needle) + shift);
            hover
                .facts
                .iter()
                .find_map(|fact| match fact {
                    crate::HoverFact::Dispatch(value) => Some(*value),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{needle} has a dispatch: {hover:?}"))
        };
        assert_eq!(dispatch("point.get()", 6), seal_ide_db::Dispatch::Inherent);
        assert_eq!(
            dispatch("point.draw()", 6),
            seal_ide_db::Dispatch::TraitImpl
        );
        assert_eq!(
            dispatch("point.label()", 6),
            seal_ide_db::Dispatch::DefaultTrait
        );
        assert_eq!(
            dispatch("value.label()", 6),
            seal_ide_db::Dispatch::TraitBound
        );
        assert_eq!(
            dispatch("dyn_value.draw()", 10),
            seal_ide_db::Dispatch::Dynamic
        );
        assert_eq!(dispatch("text.len()", 5), seal_ide_db::Dispatch::Intrinsic);
    }

    #[test]
    fn a_source_outside_the_workspace_is_omitted() {
        const SOURCE: &str = "module outside;\npublic func outside() {}\n";
        let mut workspace = Workspace::new();
        workspace.add_root(path("/ws"));
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), workspace);
        let file = open(&mut host, &path("/other/outside.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let hover = hover_at_offset(&host, file, offset(SOURCE, "func outside") + 5);
        assert_eq!(hover.kind, HoverKind::Function);
        assert!(
            !hover
                .facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Source(_))),
            "{hover:?}"
        );
    }

    #[test]
    fn fields_variants_and_trait_implementations_are_capped() {
        let mut source = "module capped;\npublic struct Many {\n".to_owned();
        for index in 0..25 {
            source.push_str(&format!("public field_{index}: i32,\n"));
        }
        source.push_str("}\npublic enum Choice {\n");
        for index in 0..25 {
            source.push_str(&format!("Variant_{index},\n"));
        }
        source.push_str("}\n");
        for index in 0..25 {
            source.push_str(&format!(
                "public trait Trait_{index} {{}}\nimpl Trait_{index} for Many {{}}\n"
            ));
        }
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/capped_fields.sl"), &source, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let many = hover_at(&host, file, &source, "Many");
        let fields = many
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Fields)
            .expect("fields");
        assert_eq!(fields.entries.len(), 21, "{fields:?}");
        assert_eq!(
            fields.entries.last().expect("the field cap").label,
            "+5 more"
        );
        let implementations = many
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::TraitImplementations)
            .expect("trait implementations");
        assert_eq!(implementations.entries.len(), 21, "{implementations:?}");
        assert_eq!(
            implementations
                .entries
                .last()
                .expect("the implementation cap")
                .label,
            "+5 more"
        );

        let choice = hover_at(&host, file, &source, "Choice");
        let variants = choice
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Variants)
            .expect("variants");
        assert_eq!(variants.entries.len(), 21, "{variants:?}");
        assert_eq!(
            variants.entries.last().expect("the variant cap").label,
            "+5 more"
        );
    }

    #[test]
    fn required_methods_and_impl_methods_are_capped() {
        let mut source = "module capped;\npublic trait Wide {\n".to_owned();
        for index in 0..25 {
            source.push_str(&format!("public func method_{index}(self: *Self);\n"));
        }
        source.push_str("}\npublic struct Many {}\nimpl Many {\n");
        for index in 0..25 {
            source.push_str(&format!("public func impl_{index}(self: *Self) {{}}\n"));
        }
        source.push_str("}\n");
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/capped_phase4.sl"), &source, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let wide = hover_at(&host, file, &source, "Wide");
        let required = wide
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::RequiredMethods)
            .expect("required methods");
        assert_eq!(required.entries.len(), 21, "{required:?}");
        assert_eq!(
            required.entries.last().expect("the cap marker").label,
            "+5 more"
        );

        let implementation = hover_at_offset(&host, file, offset(&source, "impl Many") + 1);
        let methods = implementation
            .sections
            .iter()
            .find(|section| section.title == crate::SectionTitle::Methods)
            .expect("impl methods");
        assert_eq!(methods.entries.len(), 21, "{methods:?}");
        assert_eq!(
            methods.entries.last().expect("the cap marker").label,
            "+5 more"
        );
    }

    #[test]
    fn punctuation_has_no_hover() {
        let (host, app, _) = hover_fixture();
        assert!(
            host.snapshot()
                .hover(app, offset(HOVER_APP, ";"), &CancellationToken::new())
                .expect("analysis succeeds")
                .is_none()
        );
    }

    #[test]
    fn a_supermacro_hover_shows_the_shape_a_caller_writes() {
        const SOURCE: &str = "module macros;\n\
            public struct Invocation { a: u64 }\n\
            public struct Expr { a: u64 }\n\
            public struct Outcome<T> { value: T }\n\
            /// Logs one message.\n\
            @supermacro(signature(target: keyword?, message: format, args: expr*), capabilities(emit))\n\
            public func info(input: Invocation) -> Outcome<Expr> { }\n\
            public func main() { info!(\"hi\"); }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/macros.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");

        let declaration = hover_at(&host, file, SOURCE, "info");
        assert_eq!(declaration.kind, HoverKind::Macro);
        assert_eq!(
            declaration
                .signature
                .as_ref()
                .map(|signature| signature.text.as_str()),
            Some("macro info(target: keyword?, message: format, args: expr*)"),
            "the declaration is described by its call site, not its binding"
        );
        assert_eq!(
            declaration.docs.as_ref().map(|docs| docs.markdown.as_str()),
            Some("Logs one message.")
        );

        let call_offset =
            u32::try_from(SOURCE.rfind("info!").expect("the call")).expect("the source is small");
        let call = hover_at_offset(&host, file, call_offset + 1);
        assert_eq!(call.subject, crate::HoverSubject::MacroCall);
        assert_eq!(
            call.signature
                .as_ref()
                .map(|signature| signature.text.as_str()),
            Some("macro info(target: keyword?, message: format, args: expr*)")
        );
    }

    #[test]
    fn a_macro_without_a_signature_hovers_as_raw_tokens() {
        const SOURCE: &str = "module macros;\n\
            public struct Invocation { a: u64 }\n\
            public struct Expr { a: u64 }\n\
            public struct Outcome<T> { value: T }\n\
            @supermacro(capabilities(emit))\n\
            public func raw(input: Invocation) -> Outcome<Expr> { }\n\
            public func main() { raw!(1); }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/raw.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let declaration = hover_at(&host, file, SOURCE, "raw");
        assert_eq!(
            declaration
                .signature
                .as_ref()
                .map(|signature| signature.text.as_str()),
            Some("macro raw(tokens)")
        );
    }

    #[test]
    fn a_declarative_call_hover_reports_the_type_it_produced() {
        const SOURCE: &str = "module macros;\n\
            public struct Pair { left: i32, right: i32 }\n\
            func make_pair() -> Pair { Pair { left: 1, right: 2 } }\n\
            macro pair -> expr { () => make_pair() }\n\
            public func main() -> Pair { pair!() }\n";
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let file = open(&mut host, &path("/ws/produced.sl"), SOURCE, 1);
        host.set_project(project(&[file]))
            .expect("the project is valid");
        let call_offset =
            u32::try_from(SOURCE.rfind("pair!").expect("the call")).expect("the source is small");
        let call = hover_at_offset(&host, file, call_offset + 1);
        assert!(
            call.facts
                .iter()
                .any(|fact| matches!(fact, crate::HoverFact::Type(ty) if ty == "Pair")),
            "the call reports what it evaluates to: {call:?}"
        );
    }

    #[test]
    fn cancellation_at_every_macro_expansion_checkpoint_stops_and_next_hover_succeeds() {
        const SOURCE: &str = "module macros;\n\
            public struct Invocation { a: u64 }\n\
            public struct Expr { a: u64 }\n\
            public struct Outcome<T> { value: T }\n\
            @supermacro(capabilities(emit))\n\
            public func raw(input: Invocation) -> Outcome<Expr> { }\n\
            public func main() { raw!(1); }\n";
        let call_offset = u32::try_from(SOURCE.rfind("raw!").expect("the call"))
            .expect("the source is small")
            + 1;
        let build = || {
            let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
            let file = open(&mut host, &path("/ws/macro-cancel.sl"), SOURCE, 1);
            host.set_project(project(&[file]))
                .expect("the project is valid");
            (host, file)
        };

        let (host, file) = build();
        let seen = Arc::new(AtomicU64::new(0));
        let recorder = Arc::clone(&seen);
        let counter = CancellationToken::new().with_check_hook(move |count| {
            recorder.store(count, Ordering::Relaxed);
        });
        let result = host.snapshot().hover(file, call_offset, &counter);
        assert!(
            result.is_ok(),
            "the uncancelled baseline hovers: {result:?}"
        );
        let total = seen.load(Ordering::Relaxed);
        assert!(
            total > 2,
            "the fixture reaches macro-host checkpoints: {total}"
        );

        for threshold in 1..=total {
            let (host, file) = build();
            let token = CancellationToken::new().cancel_after_checks(threshold);
            let result = host.snapshot().hover(file, call_offset, &token);
            assert_eq!(
                result.err(),
                Some(Cancelled::Requested),
                "threshold {threshold} of {total}"
            );
            let fresh = host
                .snapshot()
                .hover(file, call_offset, &CancellationToken::new());
            assert!(fresh.is_ok(), "the next hover succeeds: {fresh:?}");
        }
    }

    #[test]
    fn cancellation_at_every_inlay_checkpoint_stops_and_next_request_succeeds() {
        const SOURCE: &str = "func helper() -> i32 {\n  let first = 1;\n  let second = first + 1;\n  second\n}\nfunc main() -> i32 { helper() }\n";
        let build = || {
            let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
            let file = open(&mut host, &path("/ws/inlay-cancel.sl"), SOURCE, 1);
            host.set_project(project(&[file]))
                .expect("the project is valid");
            (host, file)
        };

        let (host, file) = build();
        let seen = Arc::new(AtomicU64::new(0));
        let recorder = Arc::clone(&seen);
        let counter = CancellationToken::new().with_check_hook(move |count| {
            recorder.store(count, Ordering::Relaxed);
        });
        let result = host.snapshot().inlay_hints(file, &counter);
        assert!(result.is_ok(), "the uncancelled baseline hints: {result:?}");
        let total = seen.load(Ordering::Relaxed);
        assert!(total > 2, "the fixture reaches inlay checkpoints: {total}");

        for threshold in 1..=total {
            let (host, file) = build();
            let token = CancellationToken::new().cancel_after_checks(threshold);
            let result = host.snapshot().inlay_hints(file, &token);
            assert_eq!(
                result.err(),
                Some(Cancelled::Requested),
                "threshold {threshold} of {total}"
            );
            let fresh = host.snapshot().inlay_hints(file, &CancellationToken::new());
            assert!(fresh.is_ok(), "the next request succeeds: {fresh:?}");
        }
    }

    #[test]
    fn cancellation_at_every_completion_checkpoint_stops_and_next_request_succeeds() {
        const SOURCE: &str = "func helper() {}\nfunc main() {\n  let local = 1;\n  \n}\n";
        let offset =
            u32::try_from(SOURCE.find("  \n}").expect("the caret line")).expect("small") + 2;
        let build = || {
            let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
            let file = open(&mut host, &path("/ws/completion-cancel.sl"), SOURCE, 1);
            host.set_project(project(&[file]))
                .expect("the project is valid");
            (host, file)
        };

        let (host, file) = build();
        let seen = Arc::new(AtomicU64::new(0));
        let recorder = Arc::clone(&seen);
        let counter = CancellationToken::new().with_check_hook(move |count| {
            recorder.store(count, Ordering::Relaxed);
        });
        let result =
            host.snapshot()
                .completion(file, offset, crate::CompletionOptions::default(), &counter);
        assert!(
            result.is_ok(),
            "the uncancelled baseline completes: {result:?}"
        );
        let total = seen.load(Ordering::Relaxed);
        assert!(
            total > 2,
            "the fixture reaches completion checkpoints: {total}"
        );

        for threshold in 1..=total {
            let (host, file) = build();
            let token = CancellationToken::new().cancel_after_checks(threshold);
            let result = host.snapshot().completion(
                file,
                offset,
                crate::CompletionOptions::default(),
                &token,
            );
            assert_eq!(
                result.err(),
                Some(Cancelled::Requested),
                "threshold {threshold} of {total}"
            );
            let fresh = host.snapshot().completion(
                file,
                offset,
                crate::CompletionOptions::default(),
                &CancellationToken::new(),
            );
            assert!(fresh.is_ok(), "the next completion succeeds: {fresh:?}");
        }
    }
}
