//! The project model the analysis lowers.
//!
//! The model is plain data: package names, files, exposed modules, dependency
//! aliases, and cfg values. The caller (the workspace layer) builds it from
//! manifests and the VFS; the analysis converts it into the compiler's
//! [`PackagePlan`] once per computation. Keeping the input in strings means a
//! project rebuilt from scratch compares equal to the previous one, and no
//! caller has to reach into the analysis symbol table.
//!
//! A file may belong to more than one package instance. Its identity is the
//! VFS [`FileId`], which is stable for the process; every use of the same file
//! therefore shares its parse, its spans, and its diagnostics.

use std::collections::HashSet;
use std::fmt;

use seal_def::{PackageId, PackageInstanceId};
use seal_hir::{
    CfgEnvironment, ModulePath, PackagePlan, PackagePlanDependency, PackagePlanEntry,
    PackagePlanFile, PreludeSource,
};
use seal_index::Idx;
use seal_symbol::Interner;
use seal_version::Edition;
use seal_vfs::FileId;

use crate::db::span_file;

/// The packages the analysis knows about.
///
/// The primary package is the one an editor request resolves through by
/// default (the library, then the binary, as the workspace layer decides).
/// Dependencies must appear before the package that names them, which is the
/// order [`PackagePlan`] expects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// Every package, in dependency order.
    pub packages: Vec<Package>,
    /// The index of the package editor requests resolve through.
    pub primary: usize,
}

/// One package instance and its source files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// The declared package name.
    pub name: String,
    /// The compatibility edition selected by the package.
    pub edition: Edition,
    /// The package's source files.
    pub files: Vec<PackageFile>,
    /// The module paths the package exposes.
    ///
    /// The root is the empty path. A package with no exposed module has no
    /// public API, which is legal.
    pub exposed: Vec<Vec<String>>,
    /// The packages this one may import by alias.
    pub dependencies: Vec<Dependency>,
    /// The configuration facts for this instance.
    pub cfg: CfgEnvironment,
    /// The module whose public names are implicitly in scope.
    pub prelude: Option<Prelude>,
    /// Whether the package comes from the standard library.
    ///
    /// Semantic highlighting marks a name from such a package as
    /// `defaultLibrary`. The flag travels from discovery, which is the only
    /// layer that knows the origin; it is never inferred from an index.
    pub stdlib: bool,
}

/// One source file of a package.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PackageFile {
    /// The file's VFS identity.
    pub file: FileId,
    /// Whether this is the package entry point.
    pub primary: bool,
}

/// One dependency alias of a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    /// The name the package's imports use for the dependency.
    pub alias: String,
    /// The index of the dependency package in [`Project::packages`].
    pub package: usize,
}

/// The module a package takes its implicit prelude from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prelude {
    /// The index of the package that declares the module.
    pub package: usize,
    /// The module path inside that package.
    pub module: Vec<String>,
}

/// A project model that cannot be lowered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    /// A project must name at least one package.
    Empty,
    /// The primary package index is outside `packages`.
    PrimaryOutOfRange {
        /// The requested index.
        primary: usize,
        /// The number of packages.
        packages: usize,
    },
    /// A dependency does not appear before the package that names it.
    DependencyNotBefore {
        /// The package that declares the dependency.
        package: usize,
        /// The dependency it names.
        dependency: usize,
    },
    /// A prelude names a package outside `packages`.
    PreludeOutOfRange {
        /// The package that declares the prelude.
        package: usize,
        /// The prelude package.
        prelude: usize,
    },
    /// One package lists the same file twice.
    DuplicateFile {
        /// The package that lists the file.
        package: usize,
        /// The file listed more than once.
        file: FileId,
    },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a project must contain at least one package"),
            Self::PrimaryOutOfRange { primary, packages } => write!(
                f,
                "the primary package index {primary} is outside the {packages} declared package(s)"
            ),
            Self::DependencyNotBefore {
                package,
                dependency,
            } => write!(
                f,
                "package {package} depends on package {dependency}, which does not precede it"
            ),
            Self::PreludeOutOfRange { package, prelude } => write!(
                f,
                "package {package} takes its prelude from package {prelude}, which does not exist"
            ),
            Self::DuplicateFile { package, file } => {
                write!(f, "package {package} lists file {file:?} more than once")
            }
        }
    }
}

impl std::error::Error for ProjectError {}

impl Project {
    /// Creates a project with one package and one file.
    pub fn single(name: impl Into<String>, file: FileId) -> Self {
        Self {
            packages: vec![Package {
                name: name.into(),
                edition: Edition::CURRENT,
                files: vec![PackageFile {
                    file,
                    primary: true,
                }],
                exposed: vec![Vec::new()],
                dependencies: Vec::new(),
                cfg: CfgEnvironment::default(),
                prelude: None,
                stdlib: false,
            }],
            primary: 0,
        }
    }

    /// Checks the model against the compiler's plan invariants.
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.packages.is_empty() {
            return Err(ProjectError::Empty);
        }
        if self.primary >= self.packages.len() {
            return Err(ProjectError::PrimaryOutOfRange {
                primary: self.primary,
                packages: self.packages.len(),
            });
        }
        let mut files = HashSet::with_capacity(
            self.packages
                .iter()
                .map(|package| package.files.len())
                .sum(),
        );
        for (index, package) in self.packages.iter().enumerate() {
            for dependency in &package.dependencies {
                if dependency.package >= index {
                    return Err(ProjectError::DependencyNotBefore {
                        package: index,
                        dependency: dependency.package,
                    });
                }
            }
            if let Some(prelude) = &package.prelude
                && prelude.package >= self.packages.len()
            {
                return Err(ProjectError::PreludeOutOfRange {
                    package: index,
                    prelude: prelude.package,
                });
            }
            for package_file in &package.files {
                // One compilation assigns each file to one package. The design's
                // multi-instance support builds a separate project model (and a
                // separate lowering) per instance, so a file repeated inside one
                // plan would make the module graph disagree with itself.
                if !files.insert(package_file.file) {
                    return Err(ProjectError::DuplicateFile {
                        package: index,
                        file: package_file.file,
                    });
                }
            }
        }
        Ok(())
    }

    /// Returns the package editor requests resolve through for `file`.
    ///
    /// The primary package wins when it lists the file; otherwise the first
    /// package in model order does. A file that belongs to several instances
    /// therefore has a deterministic default, and the caller can still ask for
    /// another instance explicitly.
    pub fn package_of_file(&self, file: FileId) -> Option<usize> {
        let contains = |package: &Package| package.files.iter().any(|entry| entry.file == file);
        if self.packages.get(self.primary).is_some_and(contains) {
            return Some(self.primary);
        }
        self.packages.iter().position(contains)
    }

    /// Converts the model into the compiler's package plan.
    ///
    /// Names are interned into `interner`, which must be the same table the
    /// parser used: the resulting symbols are the keys of the module graph and
    /// the item scopes.
    pub fn to_plan(&self, interner: &Interner) -> PackagePlan {
        let packages = self
            .packages
            .iter()
            .enumerate()
            .map(|(index, package)| PackagePlanEntry {
                name: interner.intern(&package.name),
                edition: package.edition,
                instance: PackageInstanceId::from_usize(index),
                files: package
                    .files
                    .iter()
                    .map(|entry| PackagePlanFile {
                        file: span_file(entry.file),
                        primary: entry.primary,
                    })
                    .collect(),
                exposed: package
                    .exposed
                    .iter()
                    .map(|path| module_path(path, interner))
                    .collect(),
                dependencies: package
                    .dependencies
                    .iter()
                    .map(|dependency| PackagePlanDependency {
                        alias: interner.intern(&dependency.alias),
                        package: PackageId::from_usize(dependency.package),
                    })
                    .collect(),
                cfg: package.cfg.clone(),
                prelude: package.prelude.as_ref().map(|prelude| PreludeSource {
                    package: PackageId::from_usize(prelude.package),
                    module: module_path(&prelude.module, interner),
                }),
                stdlib: package.stdlib,
                harness: None,
            })
            .collect();
        PackagePlan {
            packages,
            primary: PackageId::from_usize(self.primary),
        }
    }
}

/// Converts a dotted path into the compiler's module path.
fn module_path(segments: &[String], interner: &Interner) -> ModulePath {
    ModulePath::new(
        segments
            .iter()
            .map(|segment| interner.intern(segment))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use seal_hir::CfgEnvironment;
    use seal_index::Idx;
    use seal_symbol::Interner;
    use seal_version::Edition;
    use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};

    use super::{Dependency, Package, PackageFile, Prelude, Project, ProjectError};

    fn files(count: usize) -> Vec<FileId> {
        let mut batch = ChangeBatch::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/ws/file{index}.sl")).expect("path parses");
            batch.push(Change::SetFile {
                path,
                state: FileState::Absent,
            });
        }
        Vfs::new()
            .apply(&batch)
            .changed
            .into_iter()
            .map(|file| file.id)
            .collect()
    }

    fn package(name: &str, file: FileId) -> Package {
        Package {
            name: name.to_owned(),
            edition: Edition::CURRENT,
            files: vec![PackageFile {
                file,
                primary: true,
            }],
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: CfgEnvironment::default(),
            prelude: None,
            stdlib: false,
        }
    }

    #[test]
    fn a_single_project_names_one_primary_package() {
        let files = files(2);
        let project = Project::single("main", files[0]);
        assert_eq!(project.validate(), Ok(()));
        assert_eq!(project.package_of_file(files[0]), Some(0));
        assert_eq!(project.package_of_file(files[1]), None);
    }

    #[test]
    fn dependencies_must_precede_their_dependent() {
        let files = files(2);
        let mut project = Project {
            packages: vec![package("dep", files[0]), package("main", files[1])],
            primary: 1,
        };
        assert_eq!(project.validate(), Ok(()));
        project.packages[0].dependencies.push(Dependency {
            alias: "dep".to_owned(),
            package: 1,
        });
        assert_eq!(
            project.validate(),
            Err(ProjectError::DependencyNotBefore {
                package: 0,
                dependency: 1
            })
        );
    }

    #[test]
    fn the_primary_and_prelude_indices_are_checked() {
        let files = files(1);
        let mut project = Project::single("main", files[0]);
        project.primary = 1;
        assert!(matches!(
            project.validate(),
            Err(ProjectError::PrimaryOutOfRange { .. })
        ));
        project.primary = 0;
        project.packages[0].prelude = Some(Prelude {
            package: 3,
            module: vec!["prelude".to_owned()],
        });
        assert!(matches!(
            project.validate(),
            Err(ProjectError::PreludeOutOfRange { .. })
        ));
    }

    #[test]
    fn one_file_cannot_be_listed_twice() {
        let files = files(1);
        let mut project = Project::single("main", files[0]);
        project.packages[0].files.push(PackageFile {
            file: files[0],
            primary: false,
        });
        assert!(matches!(
            project.validate(),
            Err(ProjectError::DuplicateFile { .. })
        ));
    }

    #[test]
    fn an_empty_project_is_rejected() {
        let project = Project {
            packages: Vec::new(),
            primary: 0,
        };
        assert_eq!(project.validate(), Err(ProjectError::Empty));
    }

    #[test]
    fn the_plan_carries_names_paths_aliases_and_cfg() {
        let files = files(2);
        let interner = Interner::default();
        let mut project = Project {
            packages: vec![package("dep", files[0]), package("main", files[1])],
            primary: 1,
        };
        project.packages[0].exposed = vec![vec!["api".to_owned(), "shapes".to_owned()]];
        project.packages[1].dependencies.push(Dependency {
            alias: "dep".to_owned(),
            package: 0,
        });
        project.packages[1].cfg.features.insert("extra".to_owned());
        let plan = project.to_plan(&interner);
        assert_eq!(plan.packages.len(), 2);
        assert_eq!(plan.primary, seal_def::PackageId::from_usize(1));
        assert_eq!(interner.resolve(plan.packages[1].name), "main");
        assert_eq!(
            plan.packages[1].files[0].file,
            crate::db::span_file(files[1])
        );
        assert_eq!(
            interner.resolve(plan.packages[1].dependencies[0].alias),
            "dep"
        );
        assert_eq!(
            plan.packages[0].exposed[0]
                .segments()
                .iter()
                .map(|symbol| interner.resolve(*symbol))
                .collect::<Vec<_>>(),
            vec!["api", "shapes"]
        );
        assert!(plan.packages[1].cfg.features.contains("extra"));
        assert_eq!(plan.packages[1].edition, Edition::CURRENT);
    }
}
