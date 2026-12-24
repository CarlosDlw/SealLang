//! Activity leases and stale-lock cleanup for the local cache.
//!
//! A build holds an activity lease while it reads or writes the cache. Pruning
//! checks the same advisory control lock that lease acquisition uses, so a
//! prune and a build can never interleave in a way that removes an object a
//! running action still needs. Locks are removed on drop; a crash leaves a file
//! whose process id is dead, and the next cleanup removes it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::CasError;

/// The advisory lock key that serializes lease acquisition and pruning.
pub(crate) const CONTROL_LOCK_KEY: &str = "cache-control";

const LEASE_PREFIX: &str = "lease-";
const LOCK_SUFFIX: &str = ".lock";
const STALE_ADVISORY_LOCK_AGE: Duration = Duration::from_secs(60);
const STALE_LEASE_FALLBACK_AGE: Duration = Duration::from_secs(24 * 60 * 60);

static LEASE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// An active build lease removed when dropped.
#[derive(Debug)]
pub struct CacheLease {
    path: PathBuf,
}

impl CacheLease {
    pub(crate) fn acquire(root: &Path) -> Result<Self, CasError> {
        let locks = root.join("locks");
        fs::create_dir_all(&locks).map_err(|error| {
            CasError::io(
                locks.display().to_string(),
                format!("cannot create lock directory: {error}"),
            )
        })?;
        let sequence = LEASE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = locks.join(format!(
            "{LEASE_PREFIX}{}-{now}-{sequence}{LOCK_SUFFIX}",
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                CasError::io(
                    path.display().to_string(),
                    format!("cannot create lease: {error}"),
                )
            })?;
        writeln!(file, "{}", std::process::id()).map_err(|error| {
            let _ = fs::remove_file(&path);
            CasError::io(
                path.display().to_string(),
                format!("cannot write lease: {error}"),
            )
        })?;
        let _ = file.sync_all();
        Ok(Self { path })
    }
}

impl Drop for CacheLease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Result of removing dead or stale lock files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockCleanup {
    /// Number of lock files removed.
    pub removed: u64,
    /// Bytes reclaimed.
    pub bytes: u64,
}

/// Returns whether any live build lease exists under `root/locks`.
pub(crate) fn has_active_lease(root: &Path) -> Result<bool, CasError> {
    let locks = root.join("locks");
    let entries = match fs::read_dir(&locks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(CasError::io(
                locks.display().to_string(),
                format!("cannot list: {error}"),
            ));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            CasError::io(locks.display().to_string(), format!("cannot list: {error}"))
        })?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(LEASE_PREFIX) && lock_is_live(&entry.path(), true)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes advisory lock files and leases whose process is dead or whose age
/// passed the fallback threshold. Live process locks are always preserved.
pub(crate) fn cleanup_stale_locks(root: &Path) -> Result<LockCleanup, CasError> {
    let locks = root.join("locks");
    let entries = match fs::read_dir(&locks) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LockCleanup::default());
        }
        Err(error) => {
            return Err(CasError::io(
                locks.display().to_string(),
                format!("cannot list: {error}"),
            ));
        }
    };
    let mut report = LockCleanup::default();
    for entry in entries {
        let entry = entry.map_err(|error| {
            CasError::io(locks.display().to_string(), format!("cannot list: {error}"))
        })?;
        if !entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false)
        {
            continue;
        }
        let path = entry.path();
        if lock_is_live(&path, false)? {
            continue;
        }
        let bytes = fs::metadata(&path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        match fs::remove_file(&path) {
            Ok(()) => {
                report.removed += 1;
                report.bytes += bytes;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(CasError::io(
                    path.display().to_string(),
                    format!("cannot remove stale lock: {error}"),
                ));
            }
        }
    }
    Ok(report)
}

/// Returns whether an advisory lock file still belongs to a live owner.
pub(crate) fn lock_is_live(path: &Path, lease: bool) -> Result<bool, CasError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(CasError::io(
                path.display().to_string(),
                format!("cannot stat lock: {error}"),
            ));
        }
    };
    let pid = lock_owner(path);
    if let Some(pid) = pid {
        if pid == std::process::id() {
            return Ok(true);
        }
        match process_alive(pid) {
            Some(true) => return Ok(true),
            Some(false) => return Ok(false),
            None => {}
        }
    }
    let fallback = if lease {
        STALE_LEASE_FALLBACK_AGE
    } else {
        STALE_ADVISORY_LOCK_AGE
    };
    let age = metadata
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok());
    Ok(age.is_none_or(|age| age <= fallback))
}

/// Returns whether an advisory lock file is stale for acquisition purposes.
pub(crate) fn lock_is_stale(path: &Path) -> bool {
    lock_is_live(path, false).map(|live| !live).unwrap_or(false)
}

fn lock_owner(path: &Path) -> Option<u32> {
    if let Ok(text) = fs::read_to_string(path)
        && let Some(pid) = text.split_whitespace().next()
        && let Ok(pid) = pid.parse::<u32>()
    {
        return Some(pid);
    }
    let name = path.file_name()?.to_string_lossy();
    if let Some(rest) = name.strip_prefix(LEASE_PREFIX) {
        let pid = rest.split('-').next()?;
        return pid.parse::<u32>().ok();
    }
    None
}

/// Returns `Some(true)` for a live process, `Some(false)` for a dead process,
/// and `None` when liveness cannot be determined on this platform.
pub fn process_alive(pid: u32) -> Option<bool> {
    if pid == 0 {
        return Some(false);
    }
    #[cfg(target_os = "linux")]
    {
        if Path::new("/proc").is_dir() {
            return Some(Path::new(&format!("/proc/{pid}")).exists());
        }
    }
    let _ = pid;
    None
}
