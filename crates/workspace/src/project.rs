//! Project discovery: workspace roots, manifests, and the standard library.
//!
//! A workspace root is either a manifest project (it has `seal.toml`) or a
//! loose package over its `.sl` files. The standard library, when installed, is
//! prepended as ordinary packages so the analysis can resolve `core`, `std`,
//! and the prelude exactly as the compiler does. The result is
//! [`ProjectSources`]: plain paths, names, editions, and indexes, with no
//! analysis or protocol type in it.
//!
//! Discovery reads through [`ProjectFs`] for its own walks. Manifest resolution
//! still goes through `seal-project`, which owns the graph rules and currently
//! reads the host filesystem; replacing that read with the abstraction is a
//! separate phase. A root whose manifest cannot be loaded degrades to a loose
//! package and reports a warning, so one broken project never keeps the others
//! from loading.

use std::collections::BTreeMap;
use std::path::Path;

use seal_fs::{EntryKind, ProjectFs};
use seal_manifest::StdlibMode;
use seal_project::ProjectOptions;
use seal_stdlib::Stdlib;
use seal_version::Edition;
use seal_vfs::VfsPath;

/// Directory names that never hold workspace sources in a loose root.
const SKIPPED_DIRECTORIES: [&str; 2] = ["target", "seal"];

/// The packages and module structure of a set of workspace roots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSources {
    /// Every package: standard library first, then each root in workspace
    /// order, then each manifest package in dependency order.
    pub packages: Vec<PackageSources>,
    /// The package an editor request resolves through by default.
    pub primary: usize,
    /// Recoverable problems, such as a manifest that fell back to loose mode.
    pub warnings: Vec<String>,
}

/// One package and the files that make it up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageSources {
    /// The declared package name.
    pub name: String,
    /// The compatibility edition selected by the package.
    pub edition: Edition,
    /// The package's source files, in a deterministic order.
    pub files: Vec<SourceFile>,
    /// Module paths exposed to other packages. An empty path is the root.
    pub exposed: Vec<Vec<String>>,
    /// Dependency aliases and the package index each names.
    pub dependencies: Vec<DependencySources>,
    /// The module whose public names are implicitly in scope, when there is one.
    pub prelude: Option<PreludeSources>,
    /// Whether the package comes from the installed standard library.
    ///
    /// Discovery is the only place that knows a package's origin, so the model
    /// records it instead of making a consumer infer it from an index.
    pub stdlib: bool,
}

/// One source file and whether it is the package entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// The file path.
    pub path: VfsPath,
    /// Whether this is the package's primary file.
    pub primary: bool,
}

/// One dependency alias of a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencySources {
    /// The name imports use for the dependency.
    pub alias: String,
    /// The index of the dependency in [`ProjectSources::packages`].
    pub package: usize,
}

/// The module a package takes its implicit prelude from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreludeSources {
    /// The package that declares the module.
    pub package: usize,
    /// The module path inside that package.
    pub module: Vec<String>,
}

/// Discovers every package reachable from `roots`.
///
/// The standard library is loaded once, before the roots, when it is installed.
/// A root with `seal.toml` is loaded by `seal-project`; every other root is one
/// loose package. A file belongs to the deepest root that contains it, so
/// nested roots never assign one file to two packages.
pub fn load(filesystem: &dyn ProjectFs, roots: &[VfsPath]) -> ProjectSources {
    let mut warnings = Vec::new();
    if roots.is_empty() {
        return ProjectSources {
            packages: vec![loose_package("root", Vec::new())],
            primary: 0,
            warnings,
        };
    }
    let stdlib = load_stdlib(&mut warnings);
    let mut packages = match &stdlib {
        Some(stdlib) => stdlib.packages.clone(),
        None => Vec::new(),
    };
    let stdlib_count = packages.len();
    let mut primary = None;

    for root in roots {
        let offset = packages.len();
        let (mut root_packages, root_primary) =
            match load_root(filesystem, root, &stdlib, offset, &mut warnings) {
                Some(loaded) => loaded,
                None => continue,
            };
        for package in &mut root_packages {
            package
                .files
                .retain(|file| deepest_root(roots, &file.path) == Some(root));
        }
        if primary.is_none() {
            primary = Some(offset + root_primary);
        }
        packages.extend(root_packages);
    }

    let primary = primary.unwrap_or(stdlib_count).min(packages.len() - 1);
    ProjectSources {
        primary,
        packages,
        warnings,
    }
}

/// The standard library, translated once for every root.
struct StdlibSources {
    packages: Vec<PackageSources>,
    index: BTreeMap<String, usize>,
    prelude: BTreeMap<String, (usize, Vec<String>)>,
}

/// Loads the installed standard library, or reports why it is absent.
fn load_stdlib(warnings: &mut Vec<String>) -> Option<StdlibSources> {
    let stdlib = match Stdlib::load() {
        Ok(stdlib) => stdlib,
        Err(error) => {
            warnings.push(format!("standard library unavailable: {error}"));
            return None;
        }
    };
    let index: BTreeMap<String, usize> = stdlib
        .packages()
        .iter()
        .enumerate()
        .map(|(position, package)| (package.name.clone(), position))
        .collect();
    let mut packages = Vec::with_capacity(stdlib.packages().len());
    for package in stdlib.packages() {
        let primary = package
            .files
            .iter()
            .position(|file| file.ends_with(Path::new("src").join("lib.sl")))
            .unwrap_or(0);
        let mut files = Vec::with_capacity(package.files.len());
        for (position, path) in package.files.iter().enumerate() {
            match vfs_path(path) {
                Some(path) => files.push(SourceFile {
                    path,
                    primary: position == primary,
                }),
                None => warnings.push(format!(
                    "standard-library source `{}` is not a valid path",
                    path.display()
                )),
            }
        }
        let dependencies = package
            .dependencies
            .iter()
            .filter_map(|dependency| {
                index
                    .get(&dependency.package)
                    .map(|&package| DependencySources {
                        alias: dependency.alias.clone(),
                        package,
                    })
            })
            .collect();
        packages.push(PackageSources {
            name: package.name.clone(),
            edition: package.edition,
            files,
            exposed: package
                .exposed
                .iter()
                .map(|path| parse_path(path))
                .collect(),
            dependencies,
            prelude: None,
            stdlib: true,
        });
    }

    let mut prelude = BTreeMap::new();
    for package in stdlib.packages() {
        let Some(path) = stdlib.prelude_for(&package.name) else {
            continue;
        };
        let Some((source, module)) = path.split_once("::") else {
            warnings.push(format!(
                "the standard-library prelude `{path}` is not a `package::module` path"
            ));
            continue;
        };
        let Some(&package) = index.get(source) else {
            warnings.push(format!(
                "the standard-library prelude `{path}` names an unknown package"
            ));
            continue;
        };
        let module: Vec<String> = module
            .split("::")
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect();
        if module.is_empty() {
            warnings.push(format!(
                "the standard-library prelude `{path}` names the package root"
            ));
            continue;
        }
        prelude.insert(source.to_owned(), (package, module));
    }

    Some(StdlibSources {
        packages,
        index,
        prelude,
    })
}

/// Loads one root, either from its manifest or as a loose package.
fn load_root(
    filesystem: &dyn ProjectFs,
    root: &VfsPath,
    stdlib: &Option<StdlibSources>,
    offset: usize,
    warnings: &mut Vec<String>,
) -> Option<(Vec<PackageSources>, usize)> {
    let directory = Path::new(root.as_str());
    let manifest = directory.join("seal.toml");
    if filesystem
        .metadata(&manifest)
        .is_ok_and(|metadata| metadata.is_file())
    {
        match seal_project::Project::load_with(
            directory,
            &ProjectOptions {
                offline: true,
                ..ProjectOptions::default()
            },
        ) {
            Ok(project) => return Some(manifest_root(&project, stdlib, offset, warnings)),
            Err(error) => warnings.push(format!(
                "`{}` fell back to a loose package: {error}",
                manifest.display()
            )),
        }
    }
    Some((vec![loose_root(filesystem, root, stdlib)], 0))
}

/// Converts a loaded manifest project into package sources.
fn manifest_root(
    project: &seal_project::Project,
    stdlib: &Option<StdlibSources>,
    offset: usize,
    warnings: &mut Vec<String>,
) -> (Vec<PackageSources>, usize) {
    let mut packages = Vec::with_capacity(project.packages.len());
    for package in &project.packages {
        let target = package.library().or_else(|| package.targets.first());
        let mut files = Vec::new();
        match target {
            Some(target) => {
                for path in &target.files {
                    let primary = path == &target.primary;
                    match vfs_path(path) {
                        Some(path) => files.push(SourceFile { path, primary }),
                        None => warnings.push(format!(
                            "the package `{}` has an invalid source path `{}`",
                            package.name,
                            path.display()
                        )),
                    }
                }
            }
            None => {
                for (position, path) in package.files.iter().enumerate() {
                    match vfs_path(path) {
                        Some(path) => files.push(SourceFile {
                            path,
                            primary: position == 0,
                        }),
                        None => warnings.push(format!(
                            "the package `{}` has an invalid source path `{}`",
                            package.name,
                            path.display()
                        )),
                    }
                }
            }
        }

        let exposed = package
            .manifest
            .package
            .as_ref()
            .and_then(|manifest| manifest.api.as_ref())
            .map(|api| api.expose.clone())
            .filter(|exposed| !exposed.is_empty())
            .unwrap_or_else(|| vec!["root".to_owned()])
            .iter()
            .map(|path| parse_path(path))
            .collect();

        let mode = package
            .manifest
            .package
            .as_ref()
            .and_then(|manifest| manifest.stdlib)
            .unwrap_or(StdlibMode::Std);
        let mut dependencies = Vec::new();
        if let Some(stdlib) = stdlib {
            for &(alias, name) in implicit_stdlib_dependencies(mode) {
                if let Some(&index) = stdlib.index.get(name) {
                    dependencies.push(DependencySources {
                        alias: alias.to_owned(),
                        package: index,
                    });
                }
            }
        }
        for dependency in &package.dependencies {
            dependencies.push(DependencySources {
                alias: dependency.alias.clone(),
                package: offset + dependency.package,
            });
        }
        let prelude = stdlib.as_ref().and_then(|stdlib| {
            let name = match mode {
                StdlibMode::Std => "std",
                StdlibMode::Core => "core",
                StdlibMode::None => return None,
            };
            stdlib
                .prelude
                .get(name)
                .map(|(package, module)| PreludeSources {
                    package: *package,
                    module: module.clone(),
                })
        });
        packages.push(PackageSources {
            name: package.name.clone(),
            edition: package.edition,
            files,
            exposed,
            dependencies,
            prelude,
            stdlib: false,
        });
    }
    let primary = project.default_package().unwrap_or(0);
    (packages, primary)
}

/// Builds the loose package of a root from every `.sl` file below it.
fn loose_root(
    filesystem: &dyn ProjectFs,
    root: &VfsPath,
    stdlib: &Option<StdlibSources>,
) -> PackageSources {
    let mut paths = Vec::new();
    collect_sources(filesystem, Path::new(root.as_str()), &mut paths);
    paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let primary = paths
        .iter()
        .position(|path| {
            Path::new(path.as_str())
                .file_name()
                .and_then(|name| name.to_str())
                == Some("main.sl")
        })
        .unwrap_or(0);
    let files = paths
        .into_iter()
        .enumerate()
        .map(|(position, path)| SourceFile {
            path,
            primary: position == primary,
        })
        .collect();
    let mut package = loose_package(&package_name(root), files);
    package.prelude = stdlib.as_ref().and_then(|stdlib| {
        stdlib
            .prelude
            .get("std")
            .map(|(package, module)| PreludeSources {
                package: *package,
                module: module.clone(),
            })
    });
    if let Some(stdlib) = stdlib {
        for &(alias, name) in implicit_stdlib_dependencies(StdlibMode::Std) {
            if let Some(&index) = stdlib.index.get(name) {
                package.dependencies.push(DependencySources {
                    alias: alias.to_owned(),
                    package: index,
                });
            }
        }
    }
    package
}

/// Creates a loose package with the root exposed and no prelude.
fn loose_package(name: &str, files: Vec<SourceFile>) -> PackageSources {
    PackageSources {
        name: name.to_owned(),
        edition: Edition::CURRENT,
        files,
        exposed: vec![Vec::new()],
        dependencies: Vec::new(),
        prelude: None,
        stdlib: false,
    }
}

/// The dependency aliases the compiler injects for a standard-library mode.
fn implicit_stdlib_dependencies(mode: StdlibMode) -> &'static [(&'static str, &'static str)] {
    match mode {
        StdlibMode::None => &[],
        StdlibMode::Core => &[("core", "core")],
        StdlibMode::Std => &[("core", "core"), ("std", "std")],
    }
}

/// Returns the deepest root that contains `path`.
fn deepest_root<'a>(roots: &'a [VfsPath], path: &VfsPath) -> Option<&'a VfsPath> {
    roots
        .iter()
        .filter(|root| path.is_within(root))
        .max_by_key(|root| root.as_str().len())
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

/// Parses a manifest module path: `root` is empty, otherwise `::`-separated.
fn parse_path(value: &str) -> Vec<String> {
    if value == "root" {
        return Vec::new();
    }
    value
        .split("::")
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Converts an OS path into a VFS path, rejecting non-UTF-8 paths.
fn vfs_path(path: &Path) -> Option<VfsPath> {
    VfsPath::parse(path.to_str()?).ok()
}

/// Collects every `.sl` file below `directory`, without following symlinks.
fn collect_sources(filesystem: &dyn ProjectFs, directory: &Path, out: &mut Vec<VfsPath>) {
    let Ok(entries) = filesystem.read_dir(directory) else {
        return;
    };
    for entry in entries {
        let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        match entry.kind() {
            EntryKind::Directory => {
                if name.starts_with('.') || SKIPPED_DIRECTORIES.contains(&name) {
                    continue;
                }
                collect_sources(filesystem, entry.path(), out);
            }
            EntryKind::File => {
                if !name.ends_with(".sl") {
                    continue;
                }
                match vfs_path(entry.path()) {
                    Some(path) => out.push(path),
                    None => continue,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use seal_fs::{MemoryFs, RealFs};
    use seal_vfs::VfsPath;

    use super::load;

    static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

    fn path(value: &str) -> VfsPath {
        VfsPath::parse(value).expect("the path parses")
    }

    fn package<'a>(sources: &'a super::ProjectSources, name: &str) -> &'a super::PackageSources {
        sources
            .packages
            .iter()
            .find(|package| package.name == name)
            .unwrap_or_else(|| panic!("no package named `{name}`"))
    }

    #[test]
    fn a_loose_root_is_one_package_over_its_sources() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/main.sl", "func main() {}\n");
        fs.insert_file("/ws/app/util.sl", "module app::util;\n");
        fs.insert_file("/ws/target/generated.sl", "func generated() {}\n");
        fs.insert_file("/ws/.hidden/secret.sl", "func secret() {}\n");
        fs.insert_file("/ws/notes.txt", "not source");

        let sources = load(&fs, &[path("/ws")]);
        let package = package(&sources, "ws");
        assert_eq!(package.files.len(), 2, "{:?}", package.files);
        assert_eq!(package.files[0].path, path("/ws/app/util.sl"));
        assert_eq!(package.files[1].path, path("/ws/main.sl"));
        assert!(package.files[1].primary, "main.sl is the entry point");
        assert_eq!(sources.packages[sources.primary].name, "ws");
        assert!(package.exposed == vec![Vec::<String>::new()]);
    }

    #[test]
    fn a_nested_root_owns_its_files() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/main.sl", "func root() {}\n");
        fs.insert_file("/ws/lib/lib.sl", "func nested() {}\n");

        let sources = load(&fs, &[path("/ws"), path("/ws/lib")]);
        assert_eq!(package(&sources, "ws").files.len(), 1);
        assert_eq!(package(&sources, "lib").files.len(), 1);
        assert_eq!(
            package(&sources, "lib").files[0].path,
            path("/ws/lib/lib.sl")
        );
    }

    #[test]
    fn a_broken_manifest_falls_back_to_a_loose_package() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/seal.toml", "this is not toml");
        fs.insert_file("/ws/main.sl", "func main() {}\n");

        let sources = load(&fs, &[path("/ws")]);
        assert_eq!(package(&sources, "ws").files.len(), 1);
        assert!(
            sources
                .warnings
                .iter()
                .any(|warning| warning.contains("fell back to a loose package")),
            "{:?}",
            sources.warnings
        );
    }

    #[test]
    fn a_workspace_without_roots_is_one_empty_package() {
        let sources = load(&MemoryFs::new(), &[]);
        assert_eq!(sources.packages.len(), 1);
        assert!(sources.packages[0].files.is_empty());
        assert_eq!(sources.primary, 0);
    }

    /// A real directory for the manifest test; `seal-project` reads manifests
    /// from the host filesystem.
    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-workspace-{name}-{}-{}",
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
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_manifest_root_uses_the_package_and_target_files() {
        let scratch = Scratch::new("manifest");
        scratch.file(
            "seal.toml",
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
             version = \"0.1.0\"\nedition = \"2026\"\n",
        );
        scratch.file("src/main.sl", "func main() {}\n");
        scratch.file("unused.txt", "not source");
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let sources = load(&RealFs, std::slice::from_ref(&root));
        let package = package(&sources, "demo");
        assert_eq!(package.files.len(), 1, "{:?}", package.files);
        assert_eq!(
            package.files[0].path,
            path(&format!("{}/src/main.sl", root))
        );
        assert!(package.files[0].primary);
        assert_eq!(sources.packages[sources.primary].name, "demo");
    }
}
