//! The persistent expansion cache on the driver's side.
//!
//! The codec lives in `seal_expansion::cache`; this module is the store: which
//! file an invocation's identity names, how an entry gets there, and what
//! happens when the directory grows past its cap. It is the only part of the
//! compiler that lets one build read what another build computed.
//!
//! # One file per identity
//!
//! An entry is named by the same identity the in-process memo uses, written as
//! hex, so a lookup is one open and never a scan. The identity already covers
//! the definition's compiled structure, the invoking package's policy, the call
//! position, the argument and target tokens with their contexts, and the module
//! and spans; the entry adds the compiler build and the target, because one
//! directory may be shared by two of either and a result from one is not a
//! result for the other.
//!
//! # Nothing here can change a verdict
//!
//! Every failure is a miss: a file that is not there, one written by another
//! compiler, one whose checksum disagrees, one whose files are not in this build,
//! one this process cannot write. A caller that misses runs the invocation, so
//! the cache can only ever save work — never produce a different answer.
//!
//! # Concurrent builds
//!
//! Two builds may write the same entry and prune the same directory at the same
//! time. A write goes through [`seal_fs::write_atomic`], so a reader sees either
//! the whole entry or none of it. Pruning deletes only complete entries, never
//! the temporary file another process is renaming, and a process that loses the
//! race for one file simply recomputes that invocation.

mod contexts;
mod record;

#[cfg(test)]
mod tests;

pub(crate) use contexts::PassContexts;
pub(crate) use record::{Invocation, expansion};

use std::path::{Path, PathBuf};

use seal_expansion::cache::{self, ContextSink, ContextSource, Entry, Key};
use seal_hash::{Fingerprint, StableHasher};
use seal_session::Options;
use seal_span::SourceMap;
use seal_symbol::Interner;

/// The suffix of the temporary file an atomic write leaves behind.
const TEMPORARY: &str = ".tmp";

/// The directory of stored expansions and the rules for using it.
pub(crate) struct Cache {
    /// The directory every entry of this build lives in.
    directory: PathBuf,
    /// The bytes the directory may hold before it is pruned.
    cap: u64,
    /// The compiler build that writes and reads the entries.
    compiler: Fingerprint,
    /// The target triple and target properties the entries were produced for.
    target: String,
}

impl Cache {
    /// Builds the cache the session asked for, or `None` when it asked for none.
    ///
    /// The directory is created lazily, on the first store: a build that finds
    /// every entry it needs never writes to the disk.
    pub(crate) fn from_options(options: &Options) -> Option<Self> {
        Some(Self {
            directory: options.macro_cache.clone()?,
            cap: options.macro_cache_bytes,
            compiler: compiler_fingerprint(options),
            target: format!(
                "{}:{:032x}",
                options.target.as_str(),
                options.target_fingerprint().as_u128()
            ),
        })
    }

    /// Returns the key an identity is stored under.
    pub(crate) fn key(&self, identity: Fingerprint) -> Key {
        Key {
            identity,
            compiler: self.compiler,
            target: self.target.clone(),
        }
    }

    /// Returns the stored entry for `identity`, or `None` for a miss.
    ///
    /// A miss is the answer for every reason: no file, a file this build cannot
    /// read, a file written under another key, a span that names a file this
    /// build does not have. The caller runs the invocation, which is what makes
    /// a cache failure cost time instead of correctness.
    pub(crate) fn lookup(
        &self,
        identity: Fingerprint,
        source_map: &SourceMap,
        contexts: &mut dyn ContextSink,
        interner: &Interner,
    ) -> Option<Entry> {
        let path = self.path(identity);
        // The length is checked before the read so a file this build could never
        // have written cannot make the reader allocate its size.
        let metadata = std::fs::metadata(&path).ok()?;
        if metadata.len() > self.cap {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        let key = self.key(identity);
        let entry = cache::decode(&bytes, &key, source_map, contexts, interner).ok()?;
        // The entry answered, so this is the most recent use of the file: the
        // prune keeps the entries a build keeps asking for.
        touch(&path);
        Some(entry)
    }

    /// Stores one entry, then keeps the directory under its cap.
    ///
    /// An entry this build cannot write — a context the pass cannot name, a
    /// directory without permission, a full disk — is dropped silently: the
    /// invocation already produced its result, and a cache that cannot record it
    /// is a slower build, not a failed one.
    pub(crate) fn store(
        &self,
        identity: Fingerprint,
        entry: &Entry,
        source_map: &SourceMap,
        contexts: &dyn ContextSource,
        interner: &Interner,
    ) {
        let key = self.key(identity);
        let Ok(bytes) = cache::encode(&key, entry, source_map, contexts, interner) else {
            return;
        };
        // An entry at the cap would be pruned by the very store that wrote it,
        // so the cap is also the largest single entry this cache holds.
        if bytes.len() as u64 > self.cap {
            return;
        }
        if !self.prepare_directory() {
            return;
        }
        let path = self.path(identity);
        if seal_fs::write_atomic(&path, &bytes).is_err() {
            return;
        }
        restrict(&path);
        self.prune();
    }

    /// Returns the file one identity is stored in.
    fn path(&self, identity: Fingerprint) -> PathBuf {
        let name = format!("{:032x}", identity.as_u128());
        self.directory.join(name)
    }

    /// Creates the directory with the cache's permissions.
    ///
    /// The directory is owner-only because an entry can quote the source of the
    /// program that produced it.
    fn prepare_directory(&self) -> bool {
        if std::fs::create_dir_all(&self.directory).is_err() {
            return false;
        }
        restrict_directory(&self.directory);
        true
    }

    /// Removes the oldest entries until the directory fits in the cap.
    ///
    /// The size is the sum of the entries' own lengths, and the order is each
    /// file's modification time: a hit updates it, so the entries a build keeps
    /// using are the ones that stay. No index file is kept — two builds writing
    /// one index would need a lock that buys nothing, because a reader finds an
    /// entry by name and never through an index.
    fn prune(&self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // A temporary file belongs to a write that is in flight, possibly in
            // another process, and is never a complete entry.
            if name.ends_with(TEMPORARY) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let modified = metadata
                .modified()
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            total = total.saturating_add(metadata.len());
            files.push((entry.path(), metadata.len(), modified));
        }
        if total <= self.cap {
            return;
        }
        files.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in files {
            if total <= self.cap {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

/// Returns the fingerprint of the compiler build that writes entries.
///
/// It covers the crate version and the format version, so an entry written by
/// another compiler is a miss even when the identity happens to match. The
/// language version and the edition are here because they decide how the tokens
/// an entry holds are read back.
fn compiler_fingerprint(options: &Options) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_str(env!("CARGO_PKG_NAME"));
    hasher.write_str(env!("CARGO_PKG_VERSION"));
    hasher.write_u32(u32::from(cache::VERSION));
    hasher.write_u32(options.language_version.major());
    hasher.write_u32(options.language_version.minor());
    hasher.write_u32(u32::from(options.edition.year()));
    hasher.finish()
}

/// Records that `path` was used now.
///
/// The modification time is the cache's last-use record; a file that cannot be
/// touched keeps its old time and is simply pruned first.
fn touch(path: &Path) {
    let Ok(file) = std::fs::File::options().write(true).open(path) else {
        return;
    };
    let _ = file.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now()));
}

/// Makes one entry owner-only.
fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Makes the cache directory owner-only.
fn restrict_directory(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}
