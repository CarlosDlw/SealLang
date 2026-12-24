//! Whole-cache accounting, verification, and pruning.
//!
//! The build action cache is authoritative for artifacts, but the cache root
//! also holds expansion entries, legacy query payloads, temporary work
//! directories, and advisory locks. This module gives every namespace one
//! accounting and pruning path so cache sizes are measured and enforced over
//! the complete directory tree, not only over CAS objects.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use seal_cas::{
    ActionCache, ActionRecord, ActionVerifyReport, Cas, DEFAULT_CACHE_DIR, Digest,
    VerifyReport as ObjectVerifyReport, process_alive,
};

use crate::error::{BuildError, BuildResult};

/// Directory under the cache root that holds the persistent expansion cache.
pub const EXPANSION_DIR: &str = "expand";

/// Legacy directory that used to hold duplicate frontend payloads.
pub const QUERY_PAYLOAD_DIR: &str = "query-payloads";

/// Default total cache budget: 4 GiB.
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Default age after which a temporary entry with no live owner is removed:
/// 24 hours.
pub const DEFAULT_STALE_TMP_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const OBJECTS_DIR: &str = "objects";
const ACTIONS_DIR: &str = "actions";
const LOCKS_DIR: &str = "locks";
const TMP_DIR: &str = "tmp";

/// File count and byte total of one namespace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NamespaceStats {
    /// Number of regular files.
    pub entries: u64,
    /// Total bytes of those files.
    pub bytes: u64,
}

impl NamespaceStats {
    fn add(&mut self, other: NamespaceStats) {
        self.entries = self.entries.saturating_add(other.entries);
        self.bytes = self.bytes.saturating_add(other.bytes);
    }
}

/// Statistics for every namespace below one cache root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Content-addressed objects.
    pub objects: NamespaceStats,
    /// Action records.
    pub actions: NamespaceStats,
    /// Persistent macro-expansion entries.
    pub expand: NamespaceStats,
    /// Legacy query payloads retained for compatibility and cleanup.
    pub query_payloads: NamespaceStats,
    /// Temporary work files and directories.
    pub tmp: NamespaceStats,
    /// Advisory lock and activity lease files.
    pub locks: NamespaceStats,
    /// Any other regular files below the cache root.
    pub other: NamespaceStats,
    /// Sum of every namespace.
    pub total: NamespaceStats,
}

/// Result of verifying every cache namespace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheVerifyReport {
    /// Object verification result.
    pub objects: ObjectVerifyReport,
    /// Action record verification result.
    pub actions: ActionVerifyReport,
    /// Legacy query payload verification result; corrupt and obsolete files
    /// are discarded during verification.
    pub query_payloads: seal_query::VerifyReport,
    /// Expansion entries whose checksum and frame are valid.
    pub expansion_checked: u64,
    /// Expansion entries that could not be verified and were discarded.
    pub expansion_corrupt: Vec<PathBuf>,
}

/// Options for one prune pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneOptions {
    /// Maximum total bytes to keep across every namespace.
    pub max_size: Option<u64>,
    /// Remove entries whose age is at least this many seconds. Stale temporary
    /// entries use the same threshold when it is present.
    pub older_than: Option<u64>,
}

/// Summary of removed stale temporary and lock entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Temporary entries removed.
    pub tmp_removed: u64,
    /// Bytes reclaimed from temporary entries.
    pub tmp_bytes: u64,
    /// Staging files removed from cache namespaces.
    pub staging_removed: u64,
    /// Bytes reclaimed from staging files.
    pub staging_bytes: u64,
    /// Lock files removed.
    pub locks_removed: u64,
    /// Bytes reclaimed from lock files.
    pub locks_bytes: u64,
}

/// Result of one whole-cache prune pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Objects removed.
    pub objects_removed: u64,
    /// Action records removed.
    pub actions_removed: u64,
    /// Expansion entries removed.
    pub expand_removed: u64,
    /// Legacy query payloads removed.
    pub query_payloads_removed: u64,
    /// Unclassified files removed.
    pub other_removed: u64,
    /// Temporary entries removed.
    pub tmp_removed: u64,
    /// Staging files removed.
    pub staging_removed: u64,
    /// Lock files removed.
    pub locks_removed: u64,
    /// Bytes reclaimed across every namespace.
    pub bytes_reclaimed: u64,
    /// Bytes remaining below the cache root when the pass ended.
    pub remaining_bytes: u64,
    /// Another live build held a lease, so content pruning was skipped while
    /// stale temporary and lock entries were still cleaned.
    pub skipped_active: bool,
}

impl PruneReport {
    /// Returns the number of entries removed across all namespaces.
    pub fn removed(&self) -> u64 {
        self.objects_removed
            .saturating_add(self.actions_removed)
            .saturating_add(self.expand_removed)
            .saturating_add(self.query_payloads_removed)
            .saturating_add(self.other_removed)
            .saturating_add(self.tmp_removed)
            .saturating_add(self.staging_removed)
            .saturating_add(self.locks_removed)
    }
}

/// Returns the cache root for a project.
pub fn root_for_project(project_root: &Path) -> PathBuf {
    project_root.join(DEFAULT_CACHE_DIR)
}

/// Measures every namespace below `root`.
pub fn stats(root: &Path) -> BuildResult<CacheStats> {
    let mut stats = CacheStats::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(stats),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list cache `{}`: {error}",
                root.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list cache `{}`: {error}", root.display()))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            BuildError::cache(format!(
                "cannot inspect cache entry `{}`: {error}",
                entry.path().display()
            ))
        })?;
        if file_type.is_symlink() {
            continue;
        }
        let mut summary = NamespaceStats::default();
        scan_tree(&entry.path(), &mut summary)?;
        match entry.file_name().to_string_lossy().as_ref() {
            OBJECTS_DIR => stats.objects.add(summary),
            ACTIONS_DIR => stats.actions.add(summary),
            EXPANSION_DIR => stats.expand.add(summary),
            QUERY_PAYLOAD_DIR => stats.query_payloads.add(summary),
            TMP_DIR => stats.tmp.add(summary),
            LOCKS_DIR => stats.locks.add(summary),
            _ => stats.other.add(summary),
        }
    }
    for namespace in [
        stats.objects,
        stats.actions,
        stats.expand,
        stats.query_payloads,
        stats.tmp,
        stats.locks,
        stats.other,
    ] {
        stats.total.add(namespace);
    }
    Ok(stats)
}

fn scan_tree(path: &Path, summary: &mut NamespaceStats) -> BuildResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot inspect `{}`: {error}",
                path.display()
            )));
        }
    };
    if metadata.is_file() {
        summary.entries = summary.entries.saturating_add(1);
        summary.bytes = summary.bytes.saturating_add(metadata.len());
        return Ok(());
    }
    if !metadata.is_dir() {
        return Ok(());
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list `{}`: {error}",
                path.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list `{}`: {error}", path.display()))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            BuildError::cache(format!(
                "cannot inspect `{}`: {error}",
                entry.path().display()
            ))
        })?;
        if file_type.is_symlink() {
            continue;
        }
        scan_tree(&entry.path(), summary)?;
    }
    Ok(())
}

/// Verifies objects, action records, legacy payloads, and expansion entries.
///
/// Corrupt and obsolete legacy payloads and corrupt expansion entries are
/// discarded so the next build computes them again instead of failing forever.
pub fn verify(root: &Path) -> BuildResult<CacheVerifyReport> {
    if !root.exists() {
        return Ok(CacheVerifyReport::default());
    }
    let cache = ActionCache::open(root)?;
    let objects = cache.cas().verify()?;
    let actions = cache.verify()?;
    let query_payloads = seal_query::verify_directory(&root.join(QUERY_PAYLOAD_DIR))
        .map_err(|error| BuildError::cache(error.to_string()))?;
    let mut expansion_checked = 0_u64;
    let mut expansion_corrupt = Vec::new();
    let expand = root.join(EXPANSION_DIR);
    if let Ok(entries) = fs::read_dir(&expand) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name.ends_with(".tmp") {
                continue;
            }
            let is_file = entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false);
            if !is_file {
                continue;
            }
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(_) => {
                    let _ = fs::remove_file(&path);
                    expansion_corrupt.push(path);
                    continue;
                }
            };
            if seal_expansion::cache::verify(&bytes).is_ok() {
                expansion_checked += 1;
            } else {
                let _ = fs::remove_file(&path);
                expansion_corrupt.push(path);
            }
        }
    }
    expansion_corrupt.sort();
    Ok(CacheVerifyReport {
        objects,
        actions,
        query_payloads,
        expansion_checked,
        expansion_corrupt,
    })
}

/// Removes stale temporary entries, staging files, and dead lock files.
///
/// Entries owned by a live process are preserved even when they are old.
pub fn cleanup_stale(root: &Path, stale_age: Duration) -> BuildResult<CleanupReport> {
    if !root.exists() {
        return Ok(CleanupReport::default());
    }
    let cas = Cas::new(root)?;
    let mut report = CleanupReport::default();
    cleanup_locks(&cas, &mut report)?;
    cleanup_tmp(root, stale_age, &mut report)?;
    cleanup_staging(root, stale_age, &mut report)?;
    Ok(report)
}

fn cleanup_locks(cas: &Cas, report: &mut CleanupReport) -> BuildResult<()> {
    let locks = cas.cleanup_stale_locks()?;
    report.locks_removed = report.locks_removed.saturating_add(locks.removed);
    report.locks_bytes = report.locks_bytes.saturating_add(locks.bytes);
    Ok(())
}

fn cleanup_tmp(root: &Path, stale_age: Duration, report: &mut CleanupReport) -> BuildResult<()> {
    let tmp = root.join(TMP_DIR);
    let entries = match fs::read_dir(&tmp) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list `{}`: {error}",
                tmp.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list `{}`: {error}", tmp.display()))
        })?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(BuildError::cache(format!(
                    "cannot inspect `{}`: {error}",
                    path.display()
                )));
            }
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !entry_is_stale(&name, &metadata, stale_age) {
            continue;
        }
        let mut bytes = NamespaceStats::default();
        let _ = scan_tree(&path, &mut bytes);
        let removed = if metadata.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if removed.is_ok() {
            report.tmp_removed = report.tmp_removed.saturating_add(1);
            report.tmp_bytes = report.tmp_bytes.saturating_add(bytes.bytes);
        }
    }
    Ok(())
}

fn cleanup_staging(
    root: &Path,
    stale_age: Duration,
    report: &mut CleanupReport,
) -> BuildResult<()> {
    for namespace in [
        "",
        OBJECTS_DIR,
        ACTIONS_DIR,
        EXPANSION_DIR,
        QUERY_PAYLOAD_DIR,
    ] {
        let directory = if namespace.is_empty() {
            root.to_path_buf()
        } else {
            root.join(namespace)
        };
        cleanup_staging_tree(&directory, stale_age, report)?;
    }
    Ok(())
}

fn cleanup_staging_tree(
    directory: &Path,
    stale_age: Duration,
    report: &mut CleanupReport,
) -> BuildResult<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list `{}`: {error}",
                directory.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list `{}`: {error}", directory.display()))
        })?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            cleanup_staging_tree(&path, stale_age, report)?;
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !is_staging_name(&name) {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !entry_is_stale(&name, &metadata, stale_age) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            report.staging_removed = report.staging_removed.saturating_add(1);
            report.staging_bytes = report.staging_bytes.saturating_add(metadata.len());
        }
    }
    Ok(())
}

fn is_staging_name(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp")
}

fn entry_is_stale(name: &str, metadata: &fs::Metadata, stale_age: Duration) -> bool {
    if let Some(pid) = entry_pid(name) {
        if pid == std::process::id() {
            return false;
        }
        match process_alive(pid) {
            Some(true) => return false,
            Some(false) => return true,
            None => {}
        }
    }
    let age = metadata
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .unwrap_or_default();
    age >= stale_age
}

/// Extracts the owner process id from a work-directory or staging-file name.
fn entry_pid(name: &str) -> Option<u32> {
    let trimmed = name
        .strip_prefix('.')
        .unwrap_or(name)
        .strip_suffix(".tmp")
        .unwrap_or_else(|| name.strip_prefix('.').unwrap_or(name));
    let normalized = trimmed.replace('.', "-");
    let mut parts = normalized.rsplit('-');
    let _sequence = parts.next()?;
    parts.next()?.parse::<u32>().ok()
}

/// Prunes every namespace below `root`, respecting live builds and the total
/// byte budget.
///
/// The pass is idempotent and best effort: individual files that disappear
/// during the pass are skipped, and a live build lease makes the content pass
/// return [`PruneReport::skipped_active`] while stale temporary entries are
/// still cleaned.
pub fn prune(root: &Path, options: &PruneOptions) -> BuildResult<PruneReport> {
    let mut report = PruneReport::default();
    if !root.exists() {
        return Ok(report);
    }
    let cache = ActionCache::open(root)?;
    let control = cache.cas().lock_control()?;
    let stale_age = options
        .older_than
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_STALE_TMP_AGE);
    let mut cleanup = CleanupReport::default();
    cleanup_locks(cache.cas(), &mut cleanup)?;
    cleanup_tmp(root, stale_age, &mut cleanup)?;
    cleanup_staging(root, stale_age, &mut cleanup)?;
    report.tmp_removed = cleanup.tmp_removed;
    report.staging_removed = cleanup.staging_removed;
    report.locks_removed = cleanup.locks_removed;
    report.bytes_reclaimed = cleanup
        .tmp_bytes
        .saturating_add(cleanup.staging_bytes)
        .saturating_add(cleanup.locks_bytes);
    if cache.cas().has_active_lease()? {
        report.skipped_active = true;
        drop(control);
        report.remaining_bytes = stats(root)?.total.bytes;
        return Ok(report);
    }

    let mut plan = EvictionPlan::collect(root)?;
    let mut total = stats(root)?.total.bytes;
    let counts = &mut report;
    if let Some(seconds) = options.older_than {
        let threshold = Duration::from_secs(seconds);
        plan.evict_older_than(threshold, counts, &mut total);
    }
    if let Some(max_size) = options.max_size {
        plan.evict_to(max_size, counts, &mut total);
    }
    drop(control);
    report.remaining_bytes = total;
    Ok(report)
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum CandidateKind {
    Action(usize),
    Object(Option<Digest>),
    Expand,
    QueryPayload,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Candidate {
    timestamp: SystemTime,
    rank: u8,
    path: PathBuf,
    bytes: u64,
    kind: CandidateKind,
}

#[derive(Clone, Debug)]
struct ActionInfo {
    outputs: Vec<Digest>,
}

#[derive(Clone, Debug)]
struct ObjectInfo {
    path: PathBuf,
    bytes: u64,
    timestamp: SystemTime,
    digest: Digest,
}

struct EvictionPlan {
    candidates: BinaryHeap<Reverse<Candidate>>,
    actions: Vec<ActionInfo>,
    objects: BTreeMap<Digest, ObjectInfo>,
    refs: BTreeMap<Digest, usize>,
}

impl EvictionPlan {
    fn collect(root: &Path) -> BuildResult<Self> {
        let mut candidates = BinaryHeap::new();
        let mut action_paths = Vec::new();
        collect_regular_files(&root.join(ACTIONS_DIR), &mut action_paths)?;
        let mut actions = Vec::with_capacity(action_paths.len());
        let mut refs: BTreeMap<Digest, usize> = BTreeMap::new();
        for (index, entry) in action_paths.into_iter().enumerate() {
            let metadata = match fs::metadata(&entry.path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            let bytes = metadata.len();
            let timestamp = last_used(&metadata);
            let outputs = match fs::read(&entry.path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<ActionRecord>(&bytes).ok())
            {
                Some(record) => {
                    let unique: BTreeMap<Digest, ()> = record
                        .outputs
                        .iter()
                        .map(|output| (output.digest, ()))
                        .collect();
                    unique.keys().copied().collect()
                }
                None => Vec::new(),
            };
            for output in &outputs {
                *refs.entry(*output).or_insert(0) += 1;
            }
            actions.push(ActionInfo { outputs });
            candidates.push(Reverse(Candidate {
                timestamp,
                rank: 0,
                path: entry.path,
                bytes,
                kind: CandidateKind::Action(index),
            }));
        }

        let mut object_paths = Vec::new();
        collect_regular_files(&root.join(OBJECTS_DIR), &mut object_paths)?;
        let mut objects = BTreeMap::new();
        for entry in object_paths {
            let metadata = match fs::metadata(&entry.path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            let timestamp = last_used(&metadata);
            let digest = object_digest(root, &entry.path);
            let bytes = metadata.len();
            if let Some(digest) = digest
                && refs.get(&digest).copied().unwrap_or(0) > 0
            {
                objects.insert(
                    digest,
                    ObjectInfo {
                        path: entry.path,
                        bytes,
                        timestamp,
                        digest,
                    },
                );
                continue;
            }
            candidates.push(Reverse(Candidate {
                timestamp,
                rank: 1,
                path: entry.path,
                bytes,
                kind: CandidateKind::Object(digest),
            }));
        }

        for (directory, kind, rank) in [
            (EXPANSION_DIR, CandidateKind::Expand, 2_u8),
            (QUERY_PAYLOAD_DIR, CandidateKind::QueryPayload, 3_u8),
        ] {
            let mut files = Vec::new();
            collect_regular_files(&root.join(directory), &mut files)?;
            for entry in files {
                let metadata = match fs::metadata(&entry.path) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                candidates.push(Reverse(Candidate {
                    timestamp: last_used(&metadata),
                    rank,
                    path: entry.path,
                    bytes: metadata.len(),
                    kind: kind.clone(),
                }));
            }
        }

        let mut other_files = Vec::new();
        collect_other_files(root, &mut other_files)?;
        for entry in other_files {
            let metadata = match fs::metadata(&entry.path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            candidates.push(Reverse(Candidate {
                timestamp: last_used(&metadata),
                rank: 4,
                path: entry.path,
                bytes: metadata.len(),
                kind: CandidateKind::Other,
            }));
        }
        Ok(Self {
            candidates,
            actions,
            objects,
            refs,
        })
    }

    fn evict_older_than(&mut self, threshold: Duration, report: &mut PruneReport, total: &mut u64) {
        let now = SystemTime::now();
        while let Some(Reverse(candidate)) = self.candidates.peek() {
            let age = now.duration_since(candidate.timestamp).unwrap_or_default();
            if age < threshold {
                break;
            }
            let Reverse(candidate) = self.candidates.pop().expect("peeked candidate exists");
            self.remove(candidate, report, total);
        }
    }

    fn evict_to(&mut self, max_size: u64, report: &mut PruneReport, total: &mut u64) {
        while *total > max_size {
            let Some(Reverse(candidate)) = self.candidates.pop() else {
                break;
            };
            self.remove(candidate, report, total);
        }
    }

    fn remove(&mut self, candidate: Candidate, report: &mut PruneReport, total: &mut u64) {
        let removed = remove_file(&candidate.path);
        if removed {
            *total = total.saturating_sub(candidate.bytes);
            report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(candidate.bytes);
            match candidate.kind {
                CandidateKind::Action(_) => {
                    report.actions_removed = report.actions_removed.saturating_add(1);
                }
                CandidateKind::Object(_) => {
                    report.objects_removed = report.objects_removed.saturating_add(1);
                }
                CandidateKind::Expand => {
                    report.expand_removed = report.expand_removed.saturating_add(1);
                }
                CandidateKind::QueryPayload => {
                    report.query_payloads_removed = report.query_payloads_removed.saturating_add(1);
                }
                CandidateKind::Other => {
                    report.other_removed = report.other_removed.saturating_add(1);
                }
            }
        }
        if let CandidateKind::Action(index) = candidate.kind
            && (removed || !candidate.path.exists())
        {
            let outputs = self
                .actions
                .get(index)
                .map(|action| action.outputs.clone())
                .unwrap_or_default();
            for output in outputs {
                let Some(count) = self.refs.get_mut(&output) else {
                    continue;
                };
                *count = count.saturating_sub(1);
                if *count == 0
                    && let Some(object) = self.objects.remove(&output)
                {
                    self.candidates.push(Reverse(Candidate {
                        timestamp: object.timestamp,
                        rank: 1,
                        path: object.path,
                        bytes: object.bytes,
                        kind: CandidateKind::Object(Some(object.digest)),
                    }));
                }
            }
        }
    }
}

fn remove_file(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

fn last_used(metadata: &fs::Metadata) -> SystemTime {
    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)
}

struct CollectedFile {
    path: PathBuf,
}

fn collect_regular_files(directory: &Path, files: &mut Vec<CollectedFile>) -> BuildResult<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list `{}`: {error}",
                directory.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list `{}`: {error}", directory.display()))
        })?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_regular_files(&path, files)?;
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_staging_name(&name) {
            continue;
        }
        if file_type.is_file() {
            files.push(CollectedFile { path });
        }
    }
    Ok(())
}

fn collect_other_files(root: &Path, files: &mut Vec<CollectedFile>) -> BuildResult<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(BuildError::cache(format!(
                "cannot list `{}`: {error}",
                root.display()
            )));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::cache(format!("cannot list `{}`: {error}", root.display()))
        })?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            OBJECTS_DIR | ACTIONS_DIR | EXPANSION_DIR | QUERY_PAYLOAD_DIR | TMP_DIR | LOCKS_DIR
        ) {
            continue;
        }
        if file_type.is_dir() {
            collect_regular_files(&path, files)?;
        } else if file_type.is_file() && !is_staging_name(&name) {
            files.push(CollectedFile { path });
        }
    }
    Ok(())
}

fn object_digest(root: &Path, path: &Path) -> Option<Digest> {
    let relative = path.strip_prefix(root.join(OBJECTS_DIR)).ok()?;
    let mut components = relative.components();
    let shard = components.next()?.as_os_str().to_string_lossy();
    let name = components.next()?.as_os_str().to_string_lossy();
    if components.next().is_some() {
        return None;
    }
    Digest::parse(&format!("{shard}{name}")).ok()
}
