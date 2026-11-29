//! Fixture loading shared by the diagnostics oracle.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use seal_fs::RealFs;
use seal_ide::{AnalysisHost, Dependency, Edition, Package, PackageFile, Prelude, Project};
use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};
use seal_workspace::Workspace;
use seal_workspace::project::{self, ProjectSources};

const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// One temporary package on disk.
pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    pub(crate) name: String,
}

impl Fixture {
    pub(crate) fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-oracle-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("src")).expect("the fixture root is created");
        std::fs::write(
            root.join("seal.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
        )
        .expect("the manifest is written");
        Self {
            root,
            name: name.to_owned(),
        }
    }

    pub(crate) fn file(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the parent is created");
        }
        std::fs::write(path, text).expect("the source is written");
    }

    pub(crate) fn install(&self) -> AnalysisHost {
        let root =
            VfsPath::parse(self.root.to_str().expect("UTF-8 root")).expect("the root parses");
        let mut workspace = Workspace::new();
        workspace.add_root(root.clone());
        let roots = [root];
        let sources = project::load(&RealFs, &roots);
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let mut batch = ChangeBatch::new();
        let mut loaded = BTreeSet::new();
        for package in &sources.packages {
            for file in &package.files {
                if !loaded.insert(file.path.clone()) {
                    continue;
                }
                let Ok(bytes) = std::fs::read(file.path.as_str()) else {
                    continue;
                };
                let state = FileState::from_bytes(&bytes, MAX_SOURCE_BYTES);
                if !state.is_loaded() {
                    continue;
                }
                batch.push(Change::SetFile {
                    path: file.path.clone(),
                    state,
                });
            }
        }
        let change = host.vfs().apply(&batch);
        host.apply_vfs_change(&change);
        host.set_project(convert(&host, sources))
            .expect("the fixture project is valid");
        host
    }

    pub(crate) fn file_id(&self, host: &AnalysisHost, relative: &str) -> FileId {
        let path = self
            .root
            .join(relative)
            .to_str()
            .expect("UTF-8 source path")
            .to_owned();
        let path = VfsPath::parse(&path).expect("the source path parses");
        host.vfs()
            .file_id(&path)
            .expect("the fixture file is loaded")
    }

    pub(crate) fn relative(&self, path: &Path) -> Option<String> {
        path.strip_prefix(&self.root)
            .ok()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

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
