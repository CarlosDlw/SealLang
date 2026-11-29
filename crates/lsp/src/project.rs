//! Installs the workspace project into the analysis.
//!
//! `seal-workspace` decides what the packages are: it reads manifests, loads
//! the standard library, and describes every file by path. This module only
//! performs the IO policy the server owns: it reads each described file into
//! the VFS, maps the paths to file ids, and converts the description into the
//! analysis input. No manifest, dependency, or package rule lives here.

use std::collections::BTreeSet;

use seal_fs::RealFs;
use seal_ide::{
    AnalysisHost, Dependency, Edition, Package, PackageFile, Prelude, Project, ProjectError,
};
use seal_vfs::{Change, ChangeBatch, FileState, VfsPath};
use seal_workspace::Workspace;
use seal_workspace::project::{self, ProjectSources};

/// The largest source file the server reads.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

/// What one install produced.
pub(crate) struct Installed {
    /// The number of packages in the model.
    pub(crate) packages: usize,
    /// The number of files that entered the model.
    pub(crate) files: usize,
    /// Recoverable problems reported by discovery.
    pub(crate) warnings: Vec<String>,
}

/// Discovers the workspace project and installs it.
///
/// A file that cannot be read is left out of the model; a package keeps the
/// files it could load. The model is always valid, so the only error is a
/// validation failure.
pub(crate) fn install(
    host: &mut AnalysisHost,
    workspace: &Workspace,
) -> Result<Installed, ProjectError> {
    let roots: Vec<VfsPath> = workspace
        .roots()
        .iter()
        .map(|root| root.path.clone())
        .collect();
    let mut sources = project::load(&RealFs, &roots);
    let warnings = std::mem::take(&mut sources.warnings);
    let mut batch = ChangeBatch::new();
    let mut loaded = BTreeSet::new();
    for package in &sources.packages {
        for file in &package.files {
            if !loaded.insert(file.path.clone()) {
                continue;
            }
            let Some(state) = read_state(&file.path) else {
                continue;
            };
            batch.push(Change::SetFile {
                path: file.path.clone(),
                state,
            });
        }
    }
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);

    let project = convert(host, sources);
    let packages = project.packages.len();
    let files = project
        .packages
        .iter()
        .map(|package| package.files.len())
        .sum();
    host.set_project(project)?;
    Ok(Installed {
        packages,
        files,
        warnings,
    })
}

/// Converts discovered sources into the analysis model.
fn convert(host: &AnalysisHost, sources: ProjectSources) -> Project {
    let mut packages = Vec::with_capacity(sources.packages.len());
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
        packages.push(Package {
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
        });
    }
    if packages.is_empty() {
        packages.push(Package {
            name: "root".to_owned(),
            edition: Edition::CURRENT,
            files: Vec::new(),
            exposed: Vec::new(),
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        });
    }
    let primary = sources.primary.min(packages.len() - 1);
    Project { packages, primary }
}

/// Reads a source file into a VFS state, or `None` when it cannot be analyzed.
pub(crate) fn read_state(path: &VfsPath) -> Option<FileState> {
    let bytes = std::fs::read(path.as_str()).ok()?;
    let state = FileState::from_bytes(&bytes, MAX_SOURCE_BYTES);
    state.is_loaded().then_some(state)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use seal_ide::{AnalysisHost, CancellationToken};
    use seal_vfs::{Vfs, VfsPath};
    use seal_workspace::Workspace;

    use super::install;

    static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-lsp-project-{name}-{}-{}",
                std::process::id(),
                NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).expect("the scratch directory is created");
            Self { root }
        }

        fn file(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("the parent is created");
            }
            std::fs::write(path, text).expect("the file is written");
        }

        fn path(&self, relative: &str) -> VfsPath {
            VfsPath::parse(self.root.join(relative).to_str().expect("UTF-8 path"))
                .expect("the path parses")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn installed_sources_answer_module_scopes() {
        let scratch = Scratch::new("scopes");
        scratch.file("main.sl", "module app;\npublic struct Point { x: i32 }\n");
        scratch.file("util.sl", "module app::util;\nuse app::Point;\n");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages[project.primary].files.len(), 2);

        let main = host
            .vfs()
            .file_id(&scratch.path("main.sl"))
            .expect("main is loaded");
        let scope = host
            .snapshot()
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("main belongs to a module");
        assert_eq!(scope.path, vec!["app"]);
        assert_eq!(scope.entries[0].name, "Point");

        let util = host
            .vfs()
            .file_id(&scratch.path("util.sl"))
            .expect("util is loaded");
        assert!(
            host.snapshot()
                .header_diagnostics(util, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty(),
            "the import resolves against the installed package"
        );
    }

    #[test]
    fn unreadable_files_are_skipped_and_empty_roots_are_valid() {
        let scratch = Scratch::new("unreadable");
        scratch.file("main.sl", "func main() {}\n");
        scratch.file("util.sl", "module util;\n");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        let project = host.project().expect("a project");
        assert_eq!(project.packages[project.primary].files.len(), 2);

        std::fs::remove_file(scratch.root.join("util.sl")).expect("the file is removed");
        install(&mut host, &workspace).expect("a missing file must not fail the model");
        let project = host.project().expect("a project");
        accept_primary_files(project, 1);

        let empty = Scratch::new("empty");
        let mut empty_workspace = Workspace::new();
        empty_workspace.add_root(empty.path(""));
        install(&mut host, &empty_workspace).expect("an empty root is a valid project");
        accept_primary_files(host.project().expect("a project"), 0);
    }

    /// Asserts the primary package holds `expected` files.
    fn accept_primary_files(project: &seal_ide::Project, expected: usize) {
        assert_eq!(project.packages[project.primary].files.len(), expected);
    }
}
