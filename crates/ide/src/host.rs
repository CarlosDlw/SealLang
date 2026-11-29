use std::sync::Arc;

use seal_ide_db::{Project, ProjectError, RootDatabase};
use seal_vfs::{Vfs, VfsChange};
use seal_workspace::Workspace;

use crate::Analysis;

/// The mutable world owned by the server's main loop.
///
/// The host is the only writer. It applies VFS changes to the analysis
/// database, replaces the workspace model, and hands out [`Analysis`] snapshots
/// to workers. Applying a change is cheap: text is spliced by the VFS before it
/// arrives here, and no query runs at apply time.
pub struct AnalysisHost {
    db: RootDatabase,
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    revision: u64,
}

impl AnalysisHost {
    /// Creates a host over an existing snapshot and workspace.
    pub fn new(vfs: Arc<Vfs>, workspace: Workspace) -> Self {
        Self {
            db: RootDatabase::new(),
            vfs,
            workspace: Arc::new(workspace),
            revision: 0,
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
        self.db.project()
    }

    /// Returns the current analysis revision.
    ///
    /// A revision is one write transaction: a document edit, a watcher batch, a
    /// workspace change, or any combination applied together.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies a batch of file changes to the VFS and the analysis database.
    ///
    /// The revision advances only when analysis-relevant text changed. A save
    /// with identical content, a disk event for an open document, and a file
    /// state change without text do not create a revision.
    pub fn apply_vfs_change(&mut self, change: &VfsChange) {
        let mut wrote = false;
        for file in &change.changed {
            if !file.text_changed {
                continue;
            }
            match &file.text {
                Some(text) => {
                    self.db.set_file_text(file.id, Arc::clone(text));
                    wrote = true;
                }
                None => {
                    if self.db.remove_file(file.id) {
                        wrote = true;
                    }
                }
            }
        }
        self.vfs = Arc::clone(&change.vfs);
        if wrote {
            self.revision += 1;
        }
    }

    /// Replaces the semantic project model.
    ///
    /// The model is validated before it is installed: an invalid project is
    /// rejected and the previous model, if any, stays in place. Installing an
    /// equal model is a no-op and does not create a revision; installing a
    /// different one does, because it can change every package fact.
    pub fn set_project(&mut self, project: Project) -> Result<bool, ProjectError> {
        let changed = self.db.set_project(project)?;
        if changed {
            self.revision += 1;
        }
        Ok(changed)
    }

    /// Replaces the workspace model.
    pub fn set_workspace(&mut self, workspace: Workspace) {
        self.workspace = Arc::new(workspace);
        self.revision += 1;
    }

    /// Captures an immutable snapshot for a worker.
    pub fn snapshot(&self) -> Analysis {
        Analysis::new(
            self.db.clone(),
            Arc::clone(&self.vfs),
            Arc::clone(&self.workspace),
            self.revision,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
    use seal_workspace::Workspace;

    use crate::{
        AnalysisHost, CancellationToken, Cancelled, Edition, Namespace, Package, PackageFile,
        Project, SymbolKind, Visibility,
    };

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
            }],
            primary: 0,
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

    #[test]
    fn workspace_changes_create_a_revision() {
        let (mut host, _, _) = host_with("func a() {}\n");
        let before = host.revision();
        host.set_workspace(Workspace::new());
        assert_eq!(host.revision(), before + 1);
    }
}
