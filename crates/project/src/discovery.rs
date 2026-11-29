//! Finding the project manifest above a path.
//!
//! Discovery is independent of the host filesystem: it reads through
//! [`ProjectFs`], so the language server can overlay unsaved manifests and
//! tests can run entirely in memory. The walk starts at the given path and
//! ascends to the filesystem root, stopping at the first directory that
//! contains a `seal.toml`.
//!
//! A project may pin a toolchain next to its manifest (`seal-toolchain.toml`)
//! or under the conventional `seal/` directory (`seal/toolchain.toml`). The
//! flat file wins when both exist.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use seal_fs::ProjectFs;

/// The name of the project manifest.
pub const MANIFEST_NAME: &str = "seal.toml";
/// The name of a toolchain pin next to the manifest.
pub const TOOLCHAIN_MANIFEST_NAME: &str = "seal-toolchain.toml";
/// The conventional directory for project tooling files.
pub const TOOLCHAIN_DIR: &str = "seal";
/// The name of the toolchain pin inside [`TOOLCHAIN_DIR`].
pub const TOOLCHAIN_DIR_MANIFEST_NAME: &str = "toolchain.toml";

/// The files that make up a discovered project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectLayout {
    /// The directory that contains the manifest.
    pub root: PathBuf,
    /// The path of `seal.toml`.
    pub manifest: PathBuf,
    /// The toolchain pin, when the project has one.
    pub toolchain: Option<PathBuf>,
}

/// Failure while looking for a project.
#[derive(Debug)]
pub enum DiscoveryError {
    /// Inspecting a candidate path failed for a reason other than absence.
    Io {
        /// The path that could not be inspected.
        path: PathBuf,
        /// The underlying failure.
        source: io::Error,
    },
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "cannot inspect {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// Finds the nearest project root that contains `start`.
///
/// `start` may be a directory or a file; a file starts the walk at its parent.
/// A path that does not exist starts the walk at its parent. Returns
/// `Ok(None)` when no ancestor has a `seal.toml`. Any other filesystem failure
/// is reported instead of being mistaken for absence.
pub fn discover(
    filesystem: &dyn ProjectFs,
    start: &Path,
) -> Result<Option<ProjectLayout>, DiscoveryError> {
    let mut directory = match filesystem.metadata(start) {
        Ok(metadata) if metadata.is_dir() => start.to_path_buf(),
        Ok(_) => match start.parent() {
            Some(parent) => parent.to_path_buf(),
            None => return Ok(None),
        },
        Err(error) if is_missing(&error) => match start.parent() {
            Some(parent) => parent.to_path_buf(),
            None => return Ok(None),
        },
        Err(source) => {
            return Err(DiscoveryError::Io {
                path: start.to_path_buf(),
                source,
            });
        }
    };

    loop {
        let manifest = directory.join(MANIFEST_NAME);
        match filesystem.metadata(&manifest) {
            Ok(metadata) if metadata.is_file() => {
                let toolchain = find_toolchain(filesystem, &directory)?;
                return Ok(Some(ProjectLayout {
                    root: directory,
                    manifest,
                    toolchain,
                }));
            }
            Ok(_) => {}
            Err(error) if is_missing(&error) => {}
            Err(source) => {
                return Err(DiscoveryError::Io {
                    path: manifest,
                    source,
                });
            }
        }
        if !directory.pop() {
            return Ok(None);
        }
    }
}

fn find_toolchain(
    filesystem: &dyn ProjectFs,
    root: &Path,
) -> Result<Option<PathBuf>, DiscoveryError> {
    let candidates = [
        root.join(TOOLCHAIN_MANIFEST_NAME),
        root.join(TOOLCHAIN_DIR).join(TOOLCHAIN_DIR_MANIFEST_NAME),
    ];
    for candidate in candidates {
        match filesystem.metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => return Ok(Some(candidate)),
            Ok(_) => {}
            Err(error) if is_missing(&error) => {}
            Err(source) => {
                return Err(DiscoveryError::Io {
                    path: candidate,
                    source,
                });
            }
        }
    }
    Ok(None)
}

fn is_missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::{Path, PathBuf};

    use seal_fs::{DirEntry, EntryKind, MemoryFs, Metadata, ProjectFs};

    use super::{
        DiscoveryError, MANIFEST_NAME, TOOLCHAIN_DIR_MANIFEST_NAME, TOOLCHAIN_MANIFEST_NAME,
        discover,
    };

    fn project() -> MemoryFs {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/seal.toml", "[package]\nname = \"ws\"\n");
        fs.insert_file("/ws/src/main.sl", "func main {}\n");
        fs
    }

    #[test]
    fn finds_the_manifest_in_the_start_directory() {
        let fs = project();
        let layout = discover(&fs, Path::new("/ws")).expect("discovery succeeds");
        let layout = layout.expect("project exists");
        assert_eq!(layout.root, PathBuf::from("/ws"));
        assert_eq!(layout.manifest, PathBuf::from("/ws").join(MANIFEST_NAME));
        assert_eq!(layout.toolchain, None);
    }

    #[test]
    fn walks_up_from_a_nested_directory() {
        let fs = project();
        let layout = discover(&fs, Path::new("/ws/src"))
            .expect("discovery succeeds")
            .expect("project exists");
        assert_eq!(layout.root, PathBuf::from("/ws"));
    }

    #[test]
    fn starts_at_the_parent_when_given_a_file() {
        let fs = project();
        let layout = discover(&fs, Path::new("/ws/src/main.sl"))
            .expect("discovery succeeds")
            .expect("project exists");
        assert_eq!(layout.root, PathBuf::from("/ws"));
    }

    #[test]
    fn reports_no_project_outside_a_manifest() {
        let fs = MemoryFs::new();
        fs.insert_file("/other/file.sl", "x");
        assert_eq!(
            discover(&fs, Path::new("/other")).expect("discovery succeeds"),
            None
        );
    }

    #[test]
    fn prefers_the_flat_toolchain_pin() {
        let fs = project();
        fs.insert_file("/ws/seal-toolchain.toml", "version = \"1\"\n");
        fs.insert_file("/ws/seal/toolchain.toml", "version = \"2\"\n");
        let layout = discover(&fs, Path::new("/ws"))
            .expect("discovery succeeds")
            .expect("project exists");
        assert_eq!(
            layout.toolchain,
            Some(PathBuf::from("/ws").join(TOOLCHAIN_MANIFEST_NAME))
        );
    }

    #[test]
    fn finds_the_nested_toolchain_pin() {
        let fs = project();
        fs.insert_file("/ws/seal/toolchain.toml", "version = \"1\"\n");
        let layout = discover(&fs, Path::new("/ws"))
            .expect("discovery succeeds")
            .expect("project exists");
        assert_eq!(
            layout.toolchain,
            Some(
                PathBuf::from("/ws")
                    .join("seal")
                    .join(TOOLCHAIN_DIR_MANIFEST_NAME)
            )
        );
    }

    #[test]
    fn a_directory_named_seal_toml_is_not_a_manifest() {
        let fs = MemoryFs::new();
        fs.insert_dir("/ws/seal.toml");
        assert_eq!(
            discover(&fs, Path::new("/ws")).expect("discovery succeeds"),
            None
        );
    }

    #[test]
    fn surfaces_permission_failures_instead_of_pretending_absence() {
        struct Denied;
        impl ProjectFs for Denied {
            fn read(&self, _: &Path) -> io::Result<Vec<u8>> {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            }
            fn metadata(&self, path: &Path) -> io::Result<Metadata> {
                if path.ends_with(MANIFEST_NAME) {
                    Err(io::Error::from(io::ErrorKind::PermissionDenied))
                } else {
                    Ok(Metadata::new(EntryKind::Directory, 0))
                }
            }
            fn read_dir(&self, _: &Path) -> io::Result<Vec<DirEntry>> {
                Ok(Vec::new())
            }
            fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
                Ok(path.to_path_buf())
            }
        }

        let error = discover(&Denied, Path::new("/ws")).expect_err("permission is reported");
        match error {
            DiscoveryError::Io { path, source } => {
                assert!(path.ends_with(MANIFEST_NAME));
                assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
            }
        }
    }
}
