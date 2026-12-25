//! Reusable compiler sessions for in-process incremental builds.
//!
//! A watch or IDE request runs many compilations in one process. Creating a new
//! [`Session`] for every edit would discard the query database and force the
//! frontend, declarations, and every unchanged body to recompute. One-shot
//! compilations do not share queries with any other unit, so they own an
//! ephemeral session and drop it when the unit finishes; only an explicit
//! persistent caller (watch, the project worker, or an embedder that keeps a
//! session for one unit) uses this cache.
//!
//! Persistent sessions are keyed by the tracked options, the presentation and
//! resource policy that shape the session, and the compilation unit identity.
//! They retain one source generation per file version because cached values hold
//! spans into those generations. To keep a long watch bounded, the cache is
//! bounded by entry count, estimated bytes, and source generations: the least
//! recently used entry is evicted when a limit is exceeded, and a session that
//! accumulates too many source generations is replaced with a fresh one. Cached
//! values from an old session become unreachable with it; the next request
//! recomputes from a clean database.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use seal_session::{Options, Session};

/// Maximum source generations retained before a fresh session replaces the
/// cached one. Each edit of a changed file adds one generation.
pub(crate) const MAX_SOURCE_GENERATIONS: usize = 128;

/// Default maximum number of persistent sessions kept in one process.
///
/// A worker serves every target of a project, so the entry count leaves room
/// for a workspace's targets while the byte budget remains the real bound.
const MAX_PERSISTENT_SESSIONS: usize = 16;

/// Default estimated-byte budget across all persistent sessions.
const MAX_PERSISTENT_BYTES: u64 = 512 * 1024 * 1024;

struct CachedSession {
    session: Arc<Mutex<Session>>,
    last_used: u64,
}

/// A snapshot of persistent-session cache activity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg(test)]
pub(crate) struct SessionCacheStats {
    /// Persistent sessions currently retained.
    pub(crate) entries: usize,
    /// Estimated bytes retained by those sessions.
    pub(crate) bytes: u64,
    /// Session lookups served from the cache.
    pub(crate) hits: u64,
    /// Sessions created because no reusable entry existed.
    pub(crate) misses: u64,
    /// Sessions removed because of count, byte, or generation limits.
    pub(crate) evictions: u64,
}

struct SessionStore {
    entries: HashMap<String, CachedSession>,
    clock: u64,
    max_entries: usize,
    max_bytes: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl SessionStore {
    fn new(max_entries: usize, max_bytes: u64) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn next_clock(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);
        self.clock
    }

    fn estimated_bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|entry| {
                entry
                    .session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .estimated_bytes()
            })
            .sum()
    }

    fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    fn evict_lru(&mut self, keep: Option<&str>) -> bool {
        let victim = self
            .entries
            .iter()
            .filter(|(key, _)| keep != Some(key.as_str()))
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| key.clone());
        let Some(key) = victim else {
            return false;
        };
        self.entries.remove(&key);
        self.evictions = self.evictions.saturating_add(1);
        true
    }

    fn fit(&mut self, keep: &str) {
        while self.entries.len() > self.max_entries || self.estimated_bytes() > self.max_bytes {
            if !self.evict_lru(Some(keep)) {
                break;
            }
        }
    }

    fn acquire(&mut self, options: &Options, unit: &str) -> Result<Arc<Mutex<Session>>, String> {
        let key = session_key(options, unit);
        if let Some(entry) = self.entries.get(&key) {
            let reusable = entry
                .session
                .lock()
                .is_ok_and(|session| session.source_generations() <= MAX_SOURCE_GENERATIONS);
            if reusable {
                let session = Arc::clone(&entry.session);
                let clock = self.next_clock();
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.last_used = clock;
                }
                self.hits = self.hits.saturating_add(1);
                return Ok(session);
            }
            self.entries.remove(&key);
            self.evictions = self.evictions.saturating_add(1);
        }
        let session = Arc::new(Mutex::new(
            Session::new(options.clone()).map_err(|error| error.to_string())?,
        ));
        self.misses = self.misses.saturating_add(1);
        let clock = self.next_clock();
        self.entries.insert(
            key.clone(),
            CachedSession {
                session: Arc::clone(&session),
                last_used: clock,
            },
        );
        self.fit(&key);
        Ok(session)
    }

    fn release(&mut self, options: &Options, unit: &str) {
        let key = session_key(options, unit);
        self.remove(&key);
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    fn stats(&self) -> SessionCacheStats {
        SessionCacheStats {
            entries: self.entries.len(),
            bytes: self.estimated_bytes(),
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }
}

fn store() -> &'static Mutex<SessionStore> {
    static STORE: OnceLock<Mutex<SessionStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        Mutex::new(SessionStore::new(
            MAX_PERSISTENT_SESSIONS,
            MAX_PERSISTENT_BYTES,
        ))
    })
}

/// Returns the persistent session key for one compilation unit.
///
/// The options part names every session-level policy that is fixed at
/// construction, and `unit` names the planned package graph or input set.
/// Two units never share a session even when their options are equal.
fn session_key(options: &Options, unit: &str) -> String {
    format!(
        "{}:{:?}:{:?}:{}:{}:{}:{}:{}:{:?}:{}:{}:{:?}|{}",
        options.tracked_fingerprint(),
        options.error_format,
        options.color,
        options.time_passes,
        // Untracked for artifacts, but a cached session still carries the cap it
        // was created with, so a request with a different one needs its own.
        options.macro_memory_bytes,
        options.query_retained_bytes(),
        options
            .macro_cache
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        options.macro_cache_bytes,
        options.macro_spans,
        options.macro_jobs,
        options.borrowck_jobs,
        options.macro_timings,
        unit
    )
}

/// Acquires the persistent session for `(options, unit)`, creating or replacing
/// it when necessary.
pub(crate) fn acquire(options: &Options, unit: &str) -> Result<Arc<Mutex<Session>>, String> {
    store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .acquire(options, unit)
}

/// Releases the persistent session for `(options, unit)`.
///
/// A caller that knows it will not reuse the unit again drops its reference and
/// removes the entry so another unit can take the budget immediately.
pub(crate) fn release(options: &Options, unit: &str) {
    store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .release(options, unit);
}

/// Removes every persistent session.
pub(crate) fn clear() {
    store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Serializes tests that share the process-wide persistent session cache.
#[cfg(test)]
pub(crate) fn serialize_test_sessions() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Returns persistent-session cache counters for tests.
#[cfg(test)]
pub(crate) fn stats() -> SessionCacheStats {
    store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .stats()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_source(session: &Arc<Mutex<Session>>, name: &str, len: usize) {
        session
            .lock()
            .expect("session lock")
            .add_file(seal_span::FileName::virtual_name(name), "x".repeat(len))
            .expect("file registers");
    }

    #[test]
    fn identical_options_and_unit_reuse_one_session() {
        let mut store = SessionStore::new(4, 1024 * 1024);
        let options = Options::default();
        let first = store.acquire(&options, "unit-a").expect("first session");
        let second = store.acquire(&options, "unit-a").expect("second session");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(store.stats().hits, 1);
        assert_eq!(store.stats().misses, 1);
    }

    #[test]
    fn different_units_and_policies_do_not_share_a_session() {
        let mut store = SessionStore::new(4, 1024 * 1024);
        let options = Options::default();
        let first = store.acquire(&options, "unit-a").expect("first session");
        let other_unit = store.acquire(&options, "unit-b").expect("second unit");
        assert!(!Arc::ptr_eq(&first, &other_unit));
        let mut changed = options.clone();
        changed.time_passes = true;
        let other_policy = store.acquire(&changed, "unit-a").expect("other policy");
        assert!(!Arc::ptr_eq(&first, &other_policy));
    }

    #[test]
    fn release_and_clear_remove_entries() {
        let mut store = SessionStore::new(4, 1024 * 1024);
        let options = Options::default();
        let first = store.acquire(&options, "unit-a").expect("session");
        store.release(&options, "unit-a");
        assert_eq!(store.stats().entries, 0);
        let second = store.acquire(&options, "unit-a").expect("new session");
        assert!(!Arc::ptr_eq(&first, &second));
        store.clear();
        assert_eq!(store.stats().entries, 0);
    }

    #[test]
    fn entry_count_evicts_the_least_recently_used_session() {
        let mut store = SessionStore::new(2, 1024 * 1024);
        let options = Options::default();
        let first = store.acquire(&options, "unit-a").expect("a");
        let second = store.acquire(&options, "unit-b").expect("b");
        let _touch_a = store.acquire(&options, "unit-a").expect("touch a");
        let _third = store.acquire(&options, "unit-c").expect("c");
        assert_eq!(store.stats().entries, 2);
        assert_eq!(store.stats().evictions, 1);
        // `unit-a` was touched, so `unit-b` is the least recently used one.
        let first_again = store.acquire(&options, "unit-a").expect("a again");
        assert!(Arc::ptr_eq(&first, &first_again));
        let second_again = store.acquire(&options, "unit-b").expect("b again");
        assert!(!Arc::ptr_eq(&second, &second_again));
    }

    #[test]
    fn byte_limit_evicts_old_sessions() {
        let mut store = SessionStore::new(4, 1024);
        let options = Options::default();
        let first = store.acquire(&options, "unit-a").expect("a");
        add_source(&first, "a", 1200);
        let second = store.acquire(&options, "unit-b").expect("b");
        add_source(&second, "b", 100);
        // The first session alone exceeds the 1 KiB budget, so inserting the
        // second one must evict it while keeping the session being inserted.
        assert_eq!(store.stats().entries, 1);
        assert_eq!(store.stats().evictions, 1);
    }

    #[test]
    fn a_session_over_the_byte_budget_alone_is_kept() {
        let mut store = SessionStore::new(4, 100);
        let options = Options::default();
        let session = store.acquire(&options, "unit-a").expect("a");
        add_source(&session, "a", 900);
        assert_eq!(store.stats().entries, 1);
        let stats = store.stats();
        assert!(stats.bytes >= 900);
    }
}
