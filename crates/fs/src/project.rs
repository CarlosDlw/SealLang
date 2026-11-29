//! The read-only filesystem abstraction used by project discovery.
//!
//! The compiler supplies [`RealFs`]. The language server supplies an
//! overlay-aware implementation, and tests supply [`MemoryFs`], so discovery
//! logic never depends on the host filesystem and never writes.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;

/// What a path is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
}

/// The metadata discovery needs, without the platform-specific type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    kind: EntryKind,
    len: u64,
}

impl Metadata {
    /// Creates metadata for a path of the given kind and length.
    #[inline]
    pub const fn new(kind: EntryKind, len: u64) -> Self {
        Self { kind, len }
    }

    /// Returns what the path is.
    #[inline]
    pub const fn kind(self) -> EntryKind {
        self.kind
    }

    /// Returns `true` for a regular file.
    #[inline]
    pub const fn is_file(self) -> bool {
        matches!(self.kind, EntryKind::File)
    }

    /// Returns `true` for a directory.
    #[inline]
    pub const fn is_dir(self) -> bool {
        matches!(self.kind, EntryKind::Directory)
    }

    /// Returns the length in bytes, or zero for a directory.
    #[inline]
    pub const fn len(self) -> u64 {
        self.len
    }

    /// Returns `true` when the entry has zero bytes, including every directory.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// One entry returned by [`ProjectFs::read_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    path: PathBuf,
    kind: EntryKind,
}

impl DirEntry {
    /// Creates an entry for `path`.
    #[inline]
    pub fn new(path: PathBuf, kind: EntryKind) -> Self {
        Self { path, kind }
    }

    /// Returns the full path of the entry.
    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns what the entry is.
    #[inline]
    pub fn kind(&self) -> EntryKind {
        self.kind
    }

    /// Returns the final component of the entry's path.
    #[inline]
    pub fn file_name(&self) -> Option<&std::ffi::OsStr> {
        self.path.file_name()
    }
}

/// Read-only filesystem access for discovering and loading a project.
///
/// Project loading never writes, so the trait has no write operations. The
/// methods return [`io::Error`] so a failing path can be reported with its
/// [`io::ErrorKind`] instead of a string, and metadata is a plain value so an
/// in-memory implementation can serve it without inventing a platform file.
pub trait ProjectFs: Send + Sync {
    /// Returns the bytes of `path`.
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// Returns the metadata of `path`.
    fn metadata(&self, path: &Path) -> io::Result<Metadata>;

    /// Returns the entries of the directory `path`, in a deterministic order.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>>;

    /// Resolves `path` to an absolute path without `.` or `..` components.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
}

/// The host filesystem.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealFs;

impl ProjectFs for RealFs {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let metadata = fs::metadata(path)?;
        let kind = if metadata.is_dir() {
            EntryKind::Directory
        } else {
            EntryKind::File
        };
        Ok(Metadata::new(kind, metadata.len()))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let kind = if file_type.is_dir() {
                EntryKind::Directory
            } else {
                EntryKind::File
            };
            entries.push(DirEntry::new(entry.path(), kind));
        }
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }
}

/// An in-memory filesystem for tests and overlays.
///
/// Paths are normalized lexically: `.` is dropped, `..` pops a component, and
/// repeated separators collapse. Symlinks do not exist. Inserting a file
/// creates its ancestor directories, so callers do not have to declare the tree
/// before adding leaves.
#[derive(Debug, Default)]
pub struct MemoryFs {
    entries: RwLock<BTreeMap<PathBuf, Entry>>,
}

#[derive(Clone, Debug)]
enum Entry {
    File(Vec<u8>),
    Directory,
}

impl MemoryFs {
    /// Creates an empty filesystem.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file, creating its ancestors.
    pub fn insert_file(&self, path: impl AsRef<Path>, bytes: impl Into<Vec<u8>>) {
        let path = normalize(path.as_ref());
        let mut entries = self.entries_mut();
        add_ancestors(&mut entries, &path);
        entries.insert(path, Entry::File(bytes.into()));
    }

    /// Adds a directory, creating its ancestors.
    pub fn insert_dir(&self, path: impl AsRef<Path>) {
        let path = normalize(path.as_ref());
        let mut entries = self.entries_mut();
        add_ancestors(&mut entries, &path);
        entries.insert(path, Entry::Directory);
    }

    /// Returns the number of entries, files and directories alike.
    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// Returns `true` when nothing was inserted.
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    fn entries(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<PathBuf, Entry>> {
        self.entries
            .read()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn entries_mut(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<PathBuf, Entry>> {
        self.entries
            .write()
            .unwrap_or_else(|error| error.into_inner())
    }
}

impl ProjectFs for MemoryFs {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let path = normalize(path);
        match self.entries().get(&path) {
            Some(Entry::File(bytes)) => Ok(bytes.clone()),
            Some(Entry::Directory) => Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                format!("{} is a directory", path.display()),
            )),
            None => Err(not_found(&path)),
        }
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let path = normalize(path);
        match self.entries().get(&path) {
            Some(Entry::File(bytes)) => Ok(Metadata::new(EntryKind::File, bytes.len() as u64)),
            Some(Entry::Directory) => Ok(Metadata::new(EntryKind::Directory, 0)),
            None => Err(not_found(&path)),
        }
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>> {
        let path = normalize(path);
        let entries = self.entries();
        match entries.get(&path) {
            Some(Entry::Directory) => {}
            Some(Entry::File(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("{} is a file", path.display()),
                ));
            }
            None => return Err(not_found(&path)),
        }
        let mut children = Vec::new();
        for (child, entry) in entries.iter() {
            if child.parent() != Some(path.as_path()) {
                continue;
            }
            let kind = match entry {
                Entry::File(_) => EntryKind::File,
                Entry::Directory => EntryKind::Directory,
            };
            children.push(DirEntry::new(child.clone(), kind));
        }
        Ok(children)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let path = normalize(path);
        if self.entries().contains_key(&path) {
            Ok(path)
        } else {
            Err(not_found(&path))
        }
    }
}

fn not_found(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{} not found", path.display()),
    )
}

/// Normalizes a path lexically without touching the filesystem.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => output.push(prefix.as_os_str()),
            Component::RootDir => output.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            Component::Normal(part) => output.push(part),
        }
    }
    if output.as_os_str().is_empty() {
        output.push(".");
    }
    output
}

fn add_ancestors(entries: &mut BTreeMap<PathBuf, Entry>, path: &Path) {
    let mut current = path.parent();
    while let Some(directory) = current {
        if directory.as_os_str().is_empty() || entries.contains_key(directory) {
            break;
        }
        entries.insert(directory.to_path_buf(), Entry::Directory);
        current = directory.parent();
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{EntryKind, MemoryFs, ProjectFs, RealFs};

    #[test]
    fn memory_fs_serves_files_and_directories() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/src/main.sl", "func main {}");
        assert!(fs.metadata(Path::new("/ws")).expect("dir exists").is_dir());
        assert_eq!(
            fs.metadata(Path::new("/ws/src/main.sl"))
                .expect("file exists")
                .len(),
            12
        );
        assert_eq!(
            fs.read(Path::new("/ws/src/main.sl")).expect("readable"),
            b"func main {}"
        );

        let entries = fs.read_dir(Path::new("/ws")).expect("readable");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path(), Path::new("/ws/src"));
        assert_eq!(entries[0].kind(), EntryKind::Directory);
    }

    #[test]
    fn memory_fs_normalizes_dot_segments() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/a/../b/c.sl", "x");
        assert!(fs.metadata(Path::new("/ws/b/c.sl")).is_ok());
        assert_eq!(
            fs.canonicalize(Path::new("/ws/./b/../b/c.sl"))
                .expect("exists"),
            PathBuf::from("/ws/b/c.sl")
        );
    }

    #[test]
    fn memory_fs_reports_missing_paths_and_wrong_kinds() {
        let fs = MemoryFs::new();
        fs.insert_file("/ws/file", "x");
        assert_eq!(
            fs.read(Path::new("/ws/missing"))
                .expect_err("missing")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            fs.read(Path::new("/ws"))
                .expect_err("a directory is not a file")
                .kind(),
            io::ErrorKind::IsADirectory
        );
        assert_eq!(
            fs.read_dir(Path::new("/ws/file"))
                .expect_err("a file is not a directory")
                .kind(),
            io::ErrorKind::NotADirectory
        );
    }

    #[test]
    fn real_fs_reads_the_host_tree() {
        let root = std::env::temp_dir().join(format!("seal-fs-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("nested")).expect("temp tree");
        std::fs::write(root.join("seal.toml"), "[package]\nname = \"x\"\n").expect("manifest");

        let fs = RealFs;
        let canonical = fs.canonicalize(&root).expect("root canonicalizes");
        assert_eq!(canonical, root);
        assert!(
            fs.metadata(&root.join("seal.toml"))
                .expect("manifest metadata")
                .is_file()
        );
        let entries = fs.read_dir(&root).expect("root readable");
        assert!(
            entries
                .iter()
                .any(|entry| entry.file_name() == Some("seal.toml".as_ref()))
        );

        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
