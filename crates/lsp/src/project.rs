//! Builds the analysis project from the workspace roots.
//!
//! The server has no manifest layer yet: a root is one package, and every
//! `.sl` file below it (minus nested roots, which own their own files) belongs
//! to that package. The package has no dependencies and no prelude, which is
//! exactly what the compiler needs to lower a module tree and answer module
//! scopes for the files on disk.
//!
//! Loading is a snapshot operation: the server calls it on initialization, on
//! a workspace-folder change, and when a saved file is not in the project yet.
//! Text read here is the disk layer of the VFS; an open document's overlay
//! still wins for analysis, because the VFS resolves overlay before disk.
//!
//! Manifests, dependency graphs, package instances, and the standard library
//! belong to project discovery, which the workspace crate reserves for a later
//! milestone. When that lands, this module is where the richer model replaces
//! the root-per-package rule.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use seal_ide::{AnalysisHost, Edition, Package, PackageFile, Project, ProjectError};
use seal_vfs::{Change, ChangeBatch, FileState, VfsPath};
use seal_workspace::Workspace;

/// The largest source file the loader reads.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

/// Directory names that never hold workspace sources.
const SKIPPED_DIRECTORIES: [&str; 2] = ["target", "seal"];

/// Scans every root and installs the resulting project.
///
/// Returns the number of source files that entered the model. A file that
/// cannot be read, is not UTF-8, or is above the size cap is left out rather
/// than registered as empty: an empty file would make a missing name look
/// real, while an absent file only keeps that one file out of the model.
///
/// The model is always valid, so the only error is a validation failure.
pub(crate) fn load(host: &mut AnalysisHost, workspace: &Workspace) -> Result<usize, ProjectError> {
    let mut batch = ChangeBatch::new();
    let mut groups: Vec<RootSources> = workspace
        .roots()
        .iter()
        .map(|root| RootSources {
            name: package_name(&root.path),
            files: Vec::new(),
        })
        .collect();
    for (index, root) in workspace.roots().iter().enumerate() {
        let mut paths = Vec::new();
        collect_sources(Path::new(root.path.as_str()), &mut paths);
        // A nested root owns its files. Without this filter the outer root
        // would list them too, and the project would assign one file to two
        // packages, which the compiler's plan forbids.
        paths.retain(|path| {
            workspace
                .root_for_path(path)
                .is_some_and(|owner| owner.id == root.id)
        });
        paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        let mut seen = HashSet::with_capacity(paths.len());
        for path in paths {
            if !seen.insert(path.clone()) {
                continue;
            }
            let Some(state) = read_state(&path) else {
                continue;
            };
            batch.push(Change::SetFile {
                path: path.clone(),
                state,
            });
            groups[index].files.push(path);
        }
    }

    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);
    let project = build_project(host, groups);
    let count = project
        .packages
        .iter()
        .map(|package| package.files.len())
        .sum();
    host.set_project(project)?;
    Ok(count)
}

/// The files of one workspace root.
struct RootSources {
    name: String,
    files: Vec<VfsPath>,
}

/// Returns the package name of a root: its directory name.
fn package_name(root: &VfsPath) -> String {
    Path::new(root.as_str())
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("root")
        .to_owned()
}

/// Reads a source file into a VFS state, or `None` when it cannot be analyzed.
fn read_state(path: &VfsPath) -> Option<FileState> {
    let bytes = fs::read(path.as_str()).ok()?;
    let state = FileState::from_bytes(&bytes, MAX_SOURCE_BYTES);
    state.is_loaded().then_some(state)
}

/// Collects every `.sl` file below `directory`, without following symlinks.
fn collect_sources(directory: &Path, out: &mut Vec<VfsPath>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if file_type.is_dir() {
            if name.starts_with('.') || SKIPPED_DIRECTORIES.contains(&name.as_str()) {
                continue;
            }
            collect_sources(&entry.path(), out);
        } else if file_type.is_file() && name.ends_with(".sl") {
            match entry.path().to_str().map(VfsPath::parse) {
                Some(Ok(path)) => out.push(path),
                Some(Err(_)) | None => continue,
            }
        }
    }
}

/// Turns the discovered file groups into the analysis project.
fn build_project(host: &AnalysisHost, roots: Vec<RootSources>) -> Project {
    let mut packages = Vec::with_capacity(roots.len().max(1));
    for root in roots {
        let mut paths = Vec::new();
        for path in root.files {
            if let Some(file) = host.vfs().file_id(&path) {
                paths.push((path, file));
            }
        }
        let primary = paths
            .iter()
            .position(|(path, _)| {
                Path::new(path.as_str())
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some("main.sl")
            })
            .unwrap_or(0);
        packages.push(Package {
            name: root.name,
            edition: Edition::CURRENT,
            files: paths
                .iter()
                .enumerate()
                .map(|(index, (_, file))| PackageFile {
                    file: *file,
                    primary: index == primary,
                })
                .collect(),
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
        });
    }
    if packages.is_empty() {
        // A workspace without roots still installs a model, so features answer
        // an empty package instead of reporting "no project".
        packages.push(Package {
            name: "root".to_owned(),
            edition: Edition::CURRENT,
            files: Vec::new(),
            exposed: Vec::new(),
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
        });
    }
    Project {
        packages,
        primary: 0,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use seal_ide::{AnalysisHost, CancellationToken};
    use seal_vfs::{Vfs, VfsPath};
    use seal_workspace::Workspace;

    use super::load;

    static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

    /// A temporary directory that removes itself.
    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-lsp-{name}-{}-{}",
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

    fn host() -> AnalysisHost {
        AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new())
    }

    #[test]
    fn a_root_becomes_one_package_with_its_sources() {
        let scratch = Scratch::new("sources");
        scratch.file("main.sl", "module app;\npublic struct Point { x: i32 }\n");
        scratch.file("util.sl", "module app::util;\npublic func helper() {}\n");
        scratch.file("target/generated.sl", "func ignored() {}\n");
        scratch.file("notes.txt", "not source");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = host();
        assert_eq!(load(&mut host, &workspace), Ok(2));

        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages.len(), 1);
        assert_eq!(project.packages[0].files.len(), 2);
        assert!(project.packages[0].files.iter().any(|file| file.primary));

        let snapshot = host.snapshot();
        let main = host
            .vfs()
            .file_id(&scratch.path("main.sl"))
            .expect("main is loaded");
        let scope = snapshot
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("main belongs to a module");
        assert_eq!(scope.path, vec!["app"]);
        assert_eq!(scope.entries.len(), 1);
        assert_eq!(scope.entries[0].name, "Point");

        let util = host
            .vfs()
            .file_id(&scratch.path("util.sl"))
            .expect("util is loaded");
        let scope = snapshot
            .module_scope(util, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("util belongs to a module");
        assert_eq!(scope.path, vec!["app", "util"]);
        assert_eq!(scope.entries[0].name, "helper");

        assert!(
            host.vfs()
                .file_id(&scratch.path("target/generated.sl"))
                .is_none(),
            "build output is not a source root"
        );
    }

    #[test]
    fn a_nested_root_owns_its_own_files() {
        let scratch = Scratch::new("nested");
        scratch.file("main.sl", "func root() {}\n");
        scratch.file("lib/lib.sl", "func nested() {}\n");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));
        workspace.add_root(scratch.path("lib"));

        let mut host = host();
        assert_eq!(load(&mut host, &workspace), Ok(2));
        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages.len(), 2);
        let mut sizes: Vec<usize> = project
            .packages
            .iter()
            .map(|package| package.files.len())
            .collect();
        sizes.sort_unstable();
        assert_eq!(sizes, vec![1, 1]);
    }

    #[test]
    fn unreadable_sources_stay_out_of_the_model() {
        let scratch = Scratch::new("unreadable");
        scratch.file("main.sl", "func main() {}\n");
        let broken = scratch.root.join("broken.sl");
        std::fs::write(&broken, [0xff, 0xfe, 0x00]).expect("the file is written");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = host();
        assert_eq!(load(&mut host, &workspace), Ok(1));
        assert!(
            host.vfs().file_id(&scratch.path("broken.sl")).is_none(),
            "invalid UTF-8 is skipped, not analyzed as empty"
        );
    }

    #[test]
    fn a_workspace_without_roots_installs_an_empty_package() {
        let mut host = host();
        assert_eq!(load(&mut host, &Workspace::new()), Ok(0));
        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages.len(), 1);
        assert!(project.packages[0].files.is_empty());
    }

    #[test]
    fn a_missing_root_installs_an_empty_package() {
        let mut workspace = Workspace::new();
        workspace.add_root(VfsPath::parse("/definitely/not/a/root").expect("path parses"));
        let mut host = host();
        assert_eq!(load(&mut host, &workspace), Ok(0));
        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages.len(), 1);
        assert!(project.packages[0].files.is_empty());
    }
}
