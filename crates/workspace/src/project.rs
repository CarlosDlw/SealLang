//! Project discovery: workspace roots, manifests, and the standard library.
//!
//! A workspace root is either a manifest project (it has `seal.toml`) or a
//! loose root. In a loose root each directory that holds `.sl` files is its own
//! package, and a directory with `seal.toml` starts a manifest project, so files
//! from different folders never share a module. The standard library, when
//! installed, is prepended as ordinary packages so the analysis can resolve
//! `core`, `std`, and the prelude exactly as the compiler does. The result is
//! [`ProjectSources`]: plain paths, names, editions, and indexes, with no
//! analysis or protocol type in it.
//!
//! Discovery reads through [`ProjectFs`] for its own walks. Manifest resolution
//! still goes through `seal-project`, which owns the graph rules and currently
//! reads the host filesystem; replacing that read with the abstraction is a
//! separate phase. A root whose manifest cannot be loaded degrades to loose
//! files and reports a warning, so one broken project never keeps the others
//! from loading.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use seal_fs::{EntryKind, ProjectFs};
use seal_manifest::{StdlibMode, TargetKind};
use seal_project::{PackageSource, ProjectOptions, package_alias};
use seal_stdlib::Stdlib;
use seal_version::Edition;
use seal_vfs::VfsPath;

/// Directory names that never hold workspace sources in a loose root.
const SKIPPED_DIRECTORIES: [&str; 2] = ["target", "seal"];

/// The packages and module structure of a set of workspace roots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSources {
    /// Every package: standard library first, then the packages each root
    /// defines in workspace order, with manifest packages in dependency order.
    pub packages: Vec<PackageSources>,
    /// The package an editor request resolves through by default.
    pub primary: usize,
    /// Recoverable problems, such as a manifest that fell back to loose mode.
    pub warnings: Vec<String>,
}

/// The target facts every package of one analysis view is compiled with.
///
/// The compiler resolves these from the target triple. The editor model keeps
/// the same facts so `cfg(target)` conditions select the same items as a
/// default build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetSources {
    /// Target operating system string.
    pub target_os: String,
    /// Target architecture string.
    pub target_arch: String,
    /// Target environment string.
    pub target_env: String,
    /// Pointer width in bits.
    pub pointer_width: u8,
    /// Whether debug assertions are active in the default profile.
    pub debug_assertions: bool,
}

impl TargetSources {
    /// Returns the facts of the host target and default `dev` profile.
    fn host() -> Self {
        let triple = seal_target::host_triple();
        let spec = triple.spec();
        Self {
            target_os: triple.os().as_str().to_owned(),
            target_arch: triple.arch().as_str().to_owned(),
            target_env: String::new(),
            pointer_width: spec.pointer_width(),
            debug_assertions: true,
        }
    }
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
    /// Whether this view builds the package with `cfg(test)` active.
    pub test: bool,
    /// Whether this view builds the package with `cfg(bench)` active.
    pub bench: bool,
    /// Target facts shared by every package of this view.
    pub target: TargetSources,
    /// Declared environment values visible to `cfg(env("..."))`.
    pub env: BTreeMap<String, String>,
    /// Features enabled for this package under the view's default configuration.
    pub features: BTreeSet<String>,
}

/// One test or benchmark target that needs its own analysis view.
///
/// A target that reuses a library is covered by the base view, and a target
/// whose files the base package already owns needs no extra view. Every other
/// target becomes one view: the base packages in their production
/// configuration plus the target's own package.
#[derive(Clone, Debug)]
struct ViewRecipe {
    /// The index of the package that owns the target, in the root's list.
    package: usize,
    /// Whether the target runs tests or benchmarks.
    kind: TargetKind,
    /// The files the target compiles, with the primary file marked.
    files: Vec<SourceFile>,
    /// Whether the owning package declares a library target.
    has_library: bool,
    /// Features resolved for this target, keyed by base package index.
    features: BTreeMap<usize, BTreeSet<String>>,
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
/// A root with `seal.toml` is loaded by `seal-project`. Every other root is a
/// loose root: each of its directories is one package over the `.sl` files it
/// holds, and a nested `seal.toml` starts a manifest project. A file belongs to
/// the deepest root that contains it, so nested roots never assign one file to
/// two packages.
pub fn load(filesystem: &dyn ProjectFs, roots: &[VfsPath]) -> ProjectSources {
    let mut views = load_views(filesystem, roots);
    views.remove(0)
}

/// Discovers every analysis view of a workspace.
///
/// The first view is the editor's base view: local packages are analyzed with
/// `cfg(test)` active, so test functions and `cfg(test)` helpers are visible
/// everywhere in the code the user edits. Each test or benchmark target that
/// is not already covered by that view adds one more view: the base packages
/// in their production configuration, plus the target's own package in the
/// matching harness configuration.
///
/// Views are independent project models. A file that belongs to several test
/// targets (a shared `include` helper, for example) is compiled separately in
/// each view, exactly as the compiler compiles each target separately.
pub fn load_views(filesystem: &dyn ProjectFs, roots: &[VfsPath]) -> Vec<ProjectSources> {
    let (base, recipes) = assemble(filesystem, roots);
    let mut views = Vec::with_capacity(recipes.len() + 1);
    views.push(base.clone());
    for recipe in &recipes {
        if let Some(view) = build_view(&base, recipe) {
            views.push(view);
        }
    }
    views
}

/// Builds the base view and the recipes for every extra target view.
fn assemble(filesystem: &dyn ProjectFs, roots: &[VfsPath]) -> (ProjectSources, Vec<ViewRecipe>) {
    let mut warnings = Vec::new();
    if roots.is_empty() {
        return (
            ProjectSources {
                packages: vec![loose_package("root", Vec::new())],
                primary: 0,
                warnings,
            },
            Vec::new(),
        );
    }
    let stdlib = load_stdlib(&mut warnings);
    let mut packages = match &stdlib {
        Some(stdlib) => stdlib.packages.clone(),
        None => Vec::new(),
    };
    let stdlib_count = packages.len();
    let mut primary = None;
    let mut recipes = Vec::new();

    for root in roots {
        let offset = packages.len();
        let (mut root_packages, root_primary, mut root_recipes) =
            match load_root(filesystem, roots, root, &stdlib, offset, &mut warnings) {
                Some(loaded) => loaded,
                None => continue,
            };
        for package in &mut root_packages {
            package
                .files
                .retain(|file| deepest_root(roots, &file.path) == Some(root));
        }
        for recipe in &mut root_recipes {
            recipe
                .files
                .retain(|file| deepest_root(roots, &file.path) == Some(root));
            if recipe.files.is_empty() {
                continue;
            }
            recipe.package += offset;
            recipes.push(recipe.clone());
        }
        if primary.is_none() {
            primary = Some(offset + root_primary);
        }
        packages.extend(root_packages);
    }

    if packages.is_empty() {
        packages.push(loose_package("root", Vec::new()));
    }
    let primary = primary.unwrap_or(stdlib_count).min(packages.len() - 1);
    (
        ProjectSources {
            primary,
            packages,
            warnings,
        },
        recipes,
    )
}

/// Builds one target view from the base packages and its target recipe.
fn build_view(base: &ProjectSources, recipe: &ViewRecipe) -> Option<ProjectSources> {
    let owning = base.packages.get(recipe.package)?;
    let owned: std::collections::BTreeSet<&VfsPath> =
        owning.files.iter().map(|file| &file.path).collect();
    if recipe.files.iter().all(|file| owned.contains(&file.path)) {
        return None;
    }
    let overlaps = recipe.files.iter().any(|file| owned.contains(&file.path));
    let mut packages = base.packages.clone();
    for package in &mut packages {
        package.test = false;
        package.bench = false;
    }
    for (index, features) in &recipe.features {
        if let Some(package) = packages.get_mut(*index) {
            package.features = features.clone();
        }
    }
    let test = recipe.kind == TargetKind::Test;
    let bench = recipe.kind == TargetKind::Bench;
    let primary = if !recipe.has_library || overlaps {
        let package = &mut packages[recipe.package];
        package.files = recipe.files.clone();
        package.test = test;
        package.bench = bench;
        recipe.package
    } else {
        let alias = package_alias(&owning.name);
        let features = packages
            .get(recipe.package)
            .map(|package| package.features.clone())
            .unwrap_or_default();
        packages.push(PackageSources {
            name: owning.name.clone(),
            edition: owning.edition,
            files: recipe.files.clone(),
            exposed: vec![Vec::new()],
            dependencies: vec![DependencySources {
                alias,
                package: recipe.package,
            }],
            prelude: owning.prelude.clone(),
            stdlib: false,
            test,
            bench,
            target: owning.target.clone(),
            env: owning.env.clone(),
            features,
        });
        packages.len() - 1
    };
    Some(ProjectSources {
        packages,
        primary,
        warnings: base.warnings.clone(),
    })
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
            test: false,
            bench: false,
            target: TargetSources::host(),
            env: BTreeMap::new(),
            features: BTreeSet::new(),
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

/// Loads one root, either from its manifest or as loose directories.
fn load_root(
    filesystem: &dyn ProjectFs,
    roots: &[VfsPath],
    root: &VfsPath,
    stdlib: &Option<StdlibSources>,
    offset: usize,
    warnings: &mut Vec<String>,
) -> Option<(Vec<PackageSources>, usize, Vec<ViewRecipe>)> {
    let directory = Path::new(root.as_str());
    let manifest = directory.join("seal.toml");
    if filesystem
        .metadata(&manifest)
        .is_ok_and(|metadata| metadata.is_file())
    {
        match load_manifest(directory) {
            Ok(project) => return Some(manifest_root(&project, stdlib, offset, warnings)),
            Err(error) => warnings.push(format!(
                "`{}` fell back to a loose package: {error}",
                manifest.display()
            )),
        }
    }
    Some(load_loose_root(
        filesystem, roots, root, stdlib, offset, warnings,
    ))
}

/// Converts a loaded manifest project into package sources.
fn manifest_root(
    project: &seal_project::Project,
    stdlib: &Option<StdlibSources>,
    offset: usize,
    warnings: &mut Vec<String>,
) -> (Vec<PackageSources>, usize, Vec<ViewRecipe>) {
    let mut packages = Vec::with_capacity(project.packages.len());
    let mut recipes = Vec::new();
    let mut base_features: Vec<BTreeSet<String>> = vec![BTreeSet::new(); project.packages.len()];
    for (index, package) in project.packages.iter().enumerate() {
        let Some(target) = package.library().or_else(|| package.targets.first()) else {
            continue;
        };
        merge_default_features(project, index, target, &mut base_features, warnings);
    }
    for (package_index, package) in project.packages.iter().enumerate() {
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
        let local = matches!(package.source, PackageSource::Path);
        packages.push(PackageSources {
            name: package.name.clone(),
            edition: package.edition,
            files,
            exposed,
            dependencies,
            prelude,
            stdlib: false,
            test: local,
            bench: false,
            target: TargetSources::host(),
            env: package
                .manifest
                .env
                .iter()
                .map(|(name, value)| (name.clone(), value.value().to_owned()))
                .collect(),
            features: base_features[package_index].clone(),
        });
        if local {
            for target in &package.targets {
                if !matches!(target.kind, TargetKind::Test | TargetKind::Bench) {
                    continue;
                }
                let mut files = Vec::with_capacity(target.files.len());
                for path in &target.files {
                    let primary = path == &target.primary;
                    match vfs_path(path) {
                        Some(path) => files.push(SourceFile { path, primary }),
                        None => warnings.push(format!(
                            "the target `{}` has an invalid source path `{}`",
                            target.name,
                            path.display()
                        )),
                    }
                }
                if files.is_empty() {
                    continue;
                }
                let features =
                    target_view_features(project, offset, package_index, target, warnings);
                recipes.push(ViewRecipe {
                    package: package_index,
                    kind: target.kind,
                    files,
                    has_library: package.library().is_some(),
                    features,
                });
            }
        }
    }
    let primary = project.default_package().unwrap_or(0);
    (packages, primary, recipes)
}

/// Merges the default features of one package plan into the base view map.
fn merge_default_features(
    project: &seal_project::Project,
    package: usize,
    target: &seal_project::Target,
    features: &mut [BTreeSet<String>],
    warnings: &mut Vec<String>,
) {
    match project.default_analysis_features(package, target) {
        Ok(resolved) => {
            features[package].extend(resolved.primary);
            for (dependency, enabled) in resolved.dependencies {
                if let Some(slot) = features.get_mut(dependency) {
                    slot.extend(enabled);
                }
            }
        }
        Err(error) => warnings.push(format!(
            "the default features of the target `{}` in the package `{}` could not be resolved: {error}",
            target.name,
            project.package(package).name
        )),
    }
}

/// Resolves the feature facts of one test or benchmark target view.
///
/// Keys are base package indexes, so the view can replace the features of every
/// package the target plan reaches.
fn target_view_features(
    project: &seal_project::Project,
    offset: usize,
    package: usize,
    target: &seal_project::Target,
    warnings: &mut Vec<String>,
) -> BTreeMap<usize, BTreeSet<String>> {
    match project.default_analysis_features(package, target) {
        Ok(resolved) => {
            let mut features: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
            for (dependency, enabled) in resolved.dependencies {
                features
                    .entry(offset + dependency)
                    .or_default()
                    .extend(enabled);
            }
            features.insert(offset + package, resolved.primary);
            features
        }
        Err(error) => {
            warnings.push(format!(
                "the default features of the target `{}` in the package `{}` could not be resolved: {error}",
                target.name,
                project.package(package).name
            ));
            BTreeMap::new()
        }
    }
}

/// Builds the packages of a loose root.
///
/// Each directory is one package over the `.sl` files it holds, so two files in
/// different folders no longer share a package or a module, which is what made
/// names from one file complete and resolve in the other. A directory with
/// `seal.toml` is loaded by `seal-project` and its files are not scanned as
/// loose files.
fn load_loose_root(
    filesystem: &dyn ProjectFs,
    roots: &[VfsPath],
    root: &VfsPath,
    stdlib: &Option<StdlibSources>,
    offset: usize,
    warnings: &mut Vec<String>,
) -> (Vec<PackageSources>, usize, Vec<ViewRecipe>) {
    let directory = Path::new(root.as_str());
    let mut scan = LooseScan {
        roots,
        root,
        stdlib,
        offset,
        packages: Vec::new(),
        recipes: Vec::new(),
        primary: None,
        warnings,
    };
    scan.walk(filesystem, directory);
    if scan.packages.is_empty() {
        return (
            vec![loose_package(&directory_name(directory), Vec::new())],
            0,
            Vec::new(),
        );
    }
    (scan.packages, scan.primary.unwrap_or(0), scan.recipes)
}

/// The recursive walk of a loose root.
struct LooseScan<'a> {
    roots: &'a [VfsPath],
    root: &'a VfsPath,
    stdlib: &'a Option<StdlibSources>,
    offset: usize,
    packages: Vec<PackageSources>,
    recipes: Vec<ViewRecipe>,
    primary: Option<usize>,
    warnings: &'a mut Vec<String>,
}

impl LooseScan<'_> {
    /// Adds the packages under `directory`, stopping at nested manifests.
    fn walk(&mut self, filesystem: &dyn ProjectFs, directory: &Path) {
        let root = Path::new(self.root.as_str());
        if directory != root {
            let manifest = directory.join("seal.toml");
            if filesystem
                .metadata(&manifest)
                .is_ok_and(|metadata| metadata.is_file())
            {
                match load_manifest(directory) {
                    Ok(project) => {
                        let (packages, _, mut recipes) = manifest_root(
                            &project,
                            self.stdlib,
                            self.offset + self.packages.len(),
                            self.warnings,
                        );
                        if self.primary.is_none() {
                            self.primary = Some(self.packages.len());
                        }
                        let base = self.packages.len();
                        for recipe in &mut recipes {
                            recipe.package += base;
                        }
                        self.recipes.extend(recipes);
                        self.packages.extend(packages);
                        return;
                    }
                    Err(error) => self.warnings.push(format!(
                        "`{}` fell back to a loose package: {error}",
                        manifest.display()
                    )),
                }
            }
        }
        let Ok(mut entries) = filesystem.read_dir(directory) else {
            return;
        };
        entries.sort_by(|left, right| left.path().cmp(right.path()));
        let mut files = Vec::new();
        let mut directories = Vec::new();
        for entry in entries {
            let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            match entry.kind() {
                EntryKind::Directory => {
                    if name.starts_with('.') || SKIPPED_DIRECTORIES.contains(&name) {
                        continue;
                    }
                    directories.push(entry.path().to_path_buf());
                }
                EntryKind::File => {
                    if !name.ends_with(".sl") {
                        continue;
                    }
                    let Some(path) = vfs_path(entry.path()) else {
                        continue;
                    };
                    if deepest_root(self.roots, &path) != Some(self.root) {
                        continue;
                    }
                    files.push(path);
                }
            }
        }
        if !files.is_empty() {
            let index = self.packages.len();
            let entry_point = files.iter().any(|path| {
                Path::new(path.as_str())
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some("main.sl")
            });
            if self.primary.is_none() && directory == root && entry_point {
                self.primary = Some(index);
            }
            self.packages
                .push(loose_directory_package(directory, files, self.stdlib));
        }
        for directory in directories {
            self.walk(filesystem, &directory);
        }
    }
}

/// Builds the package of one loose directory.
fn loose_directory_package(
    directory: &Path,
    paths: Vec<VfsPath>,
    stdlib: &Option<StdlibSources>,
) -> PackageSources {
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
    let mut package = loose_package(&directory_name(directory), files);
    apply_stdlib(&mut package, stdlib);
    package
}

/// Applies the implicit `std` dependencies and prelude to a loose package.
fn apply_stdlib(package: &mut PackageSources, stdlib: &Option<StdlibSources>) {
    let Some(stdlib) = stdlib else {
        return;
    };
    package.prelude = stdlib
        .prelude
        .get("std")
        .map(|(package, module)| PreludeSources {
            package: *package,
            module: module.clone(),
        });
    for &(alias, name) in implicit_stdlib_dependencies(StdlibMode::Std) {
        if let Some(&index) = stdlib.index.get(name) {
            package.dependencies.push(DependencySources {
                alias: alias.to_owned(),
                package: index,
            });
        }
    }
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
        test: true,
        bench: false,
        target: TargetSources::host(),
        env: BTreeMap::new(),
        features: BTreeSet::new(),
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

/// Returns the package name of a root or a loose directory: its final name.
fn directory_name(directory: &Path) -> String {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("root")
        .to_owned()
}

/// Loads the manifest project rooted at `directory`.
fn load_manifest(directory: &Path) -> Result<seal_project::Project, String> {
    seal_project::Project::load_with(
        directory,
        &ProjectOptions {
            offline: true,
            ..ProjectOptions::default()
        },
    )
    .map_err(|error| error.to_string())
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use seal_fs::{MemoryFs, RealFs};
    use seal_vfs::VfsPath;

    use super::{load, load_views};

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
    fn a_loose_root_is_one_package_per_directory() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/main.sl", "func main() {}\n");
        fs.insert_file("/ws/app/util.sl", "module app::util;\n");
        fs.insert_file("/ws/target/generated.sl", "func generated() {}\n");
        fs.insert_file("/ws/.hidden/secret.sl", "func secret() {}\n");
        fs.insert_file("/ws/notes.txt", "not source");

        let sources = load(&fs, &[path("/ws")]);
        let names: Vec<&str> = sources
            .packages
            .iter()
            .map(|package| package.name.as_str())
            .collect();
        assert!(names.contains(&"ws"), "{names:?}");
        assert!(names.contains(&"app"), "{names:?}");
        assert!(!names.contains(&"generated"), "{names:?}");
        assert!(!names.contains(&"secret"), "{names:?}");

        let root = package(&sources, "ws");
        assert_eq!(root.files.len(), 1, "{:?}", root.files);
        assert_eq!(root.files[0].path, path("/ws/main.sl"));
        assert!(root.files[0].primary);
        assert_eq!(
            package(&sources, "app").files[0].path,
            path("/ws/app/util.sl")
        );
        assert_eq!(sources.packages[sources.primary].name, "ws");
        assert!(root.exposed == vec![Vec::<String>::new()]);
    }

    #[test]
    fn files_in_different_directories_are_separate_packages() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/alpha.sl", "public func alpha() {}\n");
        fs.insert_file("/ws/scratch/beta.sl", "public func beta() {}\n");

        let sources = load(&fs, &[path("/ws")]);
        let alpha = package(&sources, "ws");
        let beta = package(&sources, "scratch");
        assert_eq!(alpha.files.len(), 1, "{:?}", alpha.files);
        assert_eq!(beta.files.len(), 1, "{:?}", beta.files);
        assert_eq!(alpha.files[0].path, path("/ws/alpha.sl"));
        assert_eq!(beta.files[0].path, path("/ws/scratch/beta.sl"));
    }

    #[test]
    fn loose_files_in_one_directory_share_a_package() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/alpha.sl", "public func alpha() {}\n");
        fs.insert_file("/ws/beta.sl", "func beta() {}\n");

        let sources = load(&fs, &[path("/ws")]);
        let package = package(&sources, "ws");
        assert_eq!(package.files.len(), 2, "{:?}", package.files);
        assert_eq!(package.files[0].path, path("/ws/alpha.sl"));
        assert_eq!(package.files[1].path, path("/ws/beta.sl"));
    }

    #[test]
    fn packages_carry_host_target_facts_and_declared_env() {
        let scratch = Scratch::new("target-facts");
        scratch.file("seal.toml", &demo_manifest("\n[env]\nMODE = \"fast\"\n"));
        scratch.file("src/main.sl", "func main() {}\n");
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let sources = load(&RealFs, &[root]);
        let demo = package(&sources, "demo");
        let triple = seal_target::host_triple();
        assert_eq!(demo.target.target_os, triple.os().as_str());
        assert_eq!(demo.target.target_arch, triple.arch().as_str());
        assert_eq!(demo.target.pointer_width, triple.spec().pointer_width());
        assert!(demo.target.debug_assertions);
        assert_eq!(demo.env.get("MODE").map(String::as_str), Some("fast"));
        let stdlib = package(&sources, "core");
        assert_eq!(stdlib.target.pointer_width, demo.target.pointer_width);
        assert!(stdlib.env.is_empty());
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

    #[test]
    fn a_nested_manifest_is_its_own_project() {
        let scratch = Scratch::new("nested-manifest");
        scratch.file("main.sl", "func main() {}\n");
        scratch.file(
            "sub/seal.toml",
            "[project]\nname = \"nested\"\n\n[package]\nname = \"nested\"\n\
             version = \"0.1.0\"\nedition = \"2026\"\n",
        );
        scratch.file("sub/src/lib.sl", "public func nested() {}\n");
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let sources = load(&RealFs, std::slice::from_ref(&root));
        let loose = sources
            .packages
            .iter()
            .find(|package| package.name != "nested" && !package.stdlib)
            .expect("the loose directory is loaded");
        assert_eq!(loose.files.len(), 1, "{:?}", loose.files);
        assert!(loose.files[0].path.as_str().ends_with("/main.sl"));
        let nested = package(&sources, "nested");
        assert_eq!(nested.files.len(), 1, "{:?}", nested.files);
        assert_eq!(
            nested.files[0].path,
            path(&format!("{}/sub/src/lib.sl", root.as_str()))
        );
    }

    fn demo_manifest(extra: &str) -> String {
        format!(
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
             version = \"0.1.0\"\nedition = \"2026\"\n{extra}"
        )
    }

    #[test]
    fn a_library_and_an_integration_test_become_two_views() {
        let scratch = Scratch::new("views-integration");
        scratch.file("seal.toml", &demo_manifest(""));
        scratch.file("src/lib.sl", "public func answer() -> i32 { 42 }\n");
        scratch.file(
            "tests/check.sl",
            "@test\nfunc check() { assert(1 == 1); }\n",
        );
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let views = load_views(&RealFs, std::slice::from_ref(&root));
        assert_eq!(views.len(), 2, "one base view and one integration view");

        let base = &views[0];
        let demo = base
            .packages
            .iter()
            .position(|package| !package.stdlib && package.name == "demo")
            .expect("the package is loaded");
        assert!(base.packages[demo].test, "the base view enables cfg(test)");
        assert!(!base.packages[demo].bench);

        let view = &views[1];
        let test = &view.packages[view.primary];
        assert_eq!(test.name, "demo");
        assert!(test.test, "the test package enables cfg(test)");
        assert!(!test.bench);
        assert_eq!(test.files.len(), 1, "{:?}", test.files);
        assert!(test.files[0].path.as_str().ends_with("/tests/check.sl"));
        assert!(test.files[0].primary);
        assert_eq!(test.dependencies.len(), 1);
        assert_eq!(test.dependencies[0].alias, "demo");
        assert_eq!(test.dependencies[0].package, demo);
        assert!(
            !view.packages[demo].test,
            "the library stays in its production configuration in the test view"
        );
    }

    #[test]
    fn default_features_flow_into_every_view() {
        let scratch = Scratch::new("features");
        scratch.file(
            "seal.toml",
            &demo_manifest("\n[package.features]\ndefault = [\"llvm_23_1\"]\nllvm_23_1 = []\n"),
        );
        scratch.file("src/lib.sl", "public func llvm() -> i32 { 1 }\n");
        scratch.file(
            "tests/check.sl",
            "@test\nfunc check() { assert(1 == 1); }\n",
        );
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let views = load_views(&RealFs, std::slice::from_ref(&root));
        assert_eq!(views.len(), 2, "one base view and one test view");
        for view in &views {
            for demo in view
                .packages
                .iter()
                .filter(|package| !package.stdlib && package.name == "demo")
            {
                assert!(
                    demo.features.contains("default"),
                    "the default feature is expanded: {:?}",
                    demo.features
                );
                assert!(
                    demo.features.contains("llvm_23_1"),
                    "the named feature is enabled: {:?}",
                    demo.features
                );
            }
        }
    }

    #[test]
    fn shared_includes_compile_in_separate_views() {
        let scratch = Scratch::new("views-shared");
        scratch.file(
            "seal.toml",
            &demo_manifest(
                "\n[targets.lib]\nkind = \"lib\"\n\n\
                 [targets.a]\nkind = \"test\"\nsources = [\"tests/a.sl\"]\n\
                 include = [\"tests/support.sl\"]\n\n\
                 [targets.b]\nkind = \"test\"\nsources = [\"tests/b.sl\"]\n\
                 include = [\"tests/support.sl\"]\n",
            ),
        );
        scratch.file("src/lib.sl", "public func answer() -> i32 { 42 }\n");
        scratch.file("tests/support.sl", "internal func helper() -> i32 { 7 }\n");
        scratch.file("tests/a.sl", "@test\nfunc a() { assert(1 == 1); }\n");
        scratch.file("tests/b.sl", "@test\nfunc b() { assert(1 == 1); }\n");
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let views = load_views(&RealFs, std::slice::from_ref(&root));
        assert_eq!(views.len(), 3, "one view per test target plus the base");
        for view in &views[1..] {
            let mut files = std::collections::BTreeSet::new();
            for package in &view.packages {
                for file in &package.files {
                    assert!(
                        files.insert(file.path.clone()),
                        "a file belongs to one package in one view"
                    );
                }
            }
            let test = &view.packages[view.primary];
            assert!(
                test.files
                    .iter()
                    .any(|file| file.path.as_str().ends_with("/tests/support.sl")),
                "the shared helper is part of each target package"
            );
        }
        let a = views
            .iter()
            .skip(1)
            .find(|view| {
                view.packages[view.primary]
                    .files
                    .iter()
                    .any(|file| file.path.as_str().ends_with("/tests/a.sl"))
            })
            .expect("the target `a` has a view");
        assert!(
            !a.packages[a.primary]
                .files
                .iter()
                .any(|file| file.path.as_str().ends_with("/tests/b.sl"))
        );
    }

    #[test]
    fn a_binary_test_target_replaces_the_package_files() {
        let scratch = Scratch::new("views-binary");
        scratch.file("seal.toml", &demo_manifest(""));
        scratch.file("src/main.sl", "func main() -> i32 { 0 }\n");
        scratch.file(
            "tests/check.sl",
            "@test\nfunc check() { assert(1 == 1); }\n",
        );
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let views = load_views(&RealFs, std::slice::from_ref(&root));
        assert_eq!(views.len(), 2);
        let view = &views[1];
        let test = &view.packages[view.primary];
        assert!(test.test);
        assert_eq!(test.files.len(), 1, "{:?}", test.files);
        assert!(test.files[0].path.as_str().ends_with("/tests/check.sl"));
        assert!(
            !test
                .dependencies
                .iter()
                .any(|dependency| dependency.alias == "demo")
        );
    }

    #[test]
    fn a_unit_test_include_extends_the_library_package() {
        let scratch = Scratch::new("views-unit-include");
        scratch.file(
            "seal.toml",
            &demo_manifest(
                "\n[targets.demo]\nkind = \"lib\"\n\n\
                 [targets.demo_tests]\nkind = \"test\"\nreuse = \"demo\"\n\
                 include = [\"tests/helper.sl\"]\n",
            ),
        );
        scratch.file("src/lib.sl", "public func answer() -> i32 { 42 }\n");
        scratch.file("tests/helper.sl", "internal func helper() -> i32 { 7 }\n");
        let root = path(scratch.root.to_str().expect("UTF-8 path"));

        let views = load_views(&RealFs, std::slice::from_ref(&root));
        assert_eq!(views.len(), 2);
        let view = &views[1];
        let demo = view
            .packages
            .iter()
            .position(|package| !package.stdlib && package.name == "demo")
            .expect("the package is loaded");
        assert_eq!(view.primary, demo);
        let package = &view.packages[demo];
        assert!(package.test);
        assert_eq!(package.files.len(), 2, "{:?}", package.files);
        assert!(
            package
                .files
                .iter()
                .any(|file| file.path.as_str().ends_with("/tests/helper.sl"))
        );
    }
}
