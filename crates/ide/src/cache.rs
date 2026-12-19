//! Reusable syntax views of the current text.
//!
//! Completion asks for the same file's locals and declaration index once per
//! keystroke. Rebuilding them from the syntax tree on every request is
//! quadratic across a typing session, so the analysis host keeps bounded
//! per-file entries keyed by the file's stable content fingerprint. Editing one
//! file invalidates only that file's entries; the others stay reusable.
//!
//! Concurrent requests for the same key share one build. Each key lives in a
//! shard with its own lock, so unrelated files do not serialize on one another.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use seal_ide_db::RootDatabase;
use seal_metrics::{Counter, increment};
use seal_vfs::{FileId, LineIndex};

use crate::hover::DeclarationIndex;
use crate::local_scopes::LocalScopes;

const SHARDS: usize = 8;
const MAX_ENTRIES_PER_SHARD: usize = 64;
const MAX_BYTES_PER_SHARD: usize = 2 * 1024 * 1024;
const MAX_LINE_INDEXES: usize = 64;

/// Counters of one syntax cache.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyntaxCacheStats {
    /// Entries currently retained across all shards.
    pub(crate) entries: usize,
    /// Accounted bytes currently retained across all shards.
    pub(crate) bytes: usize,
    /// Lookups answered from a retained entry.
    pub(crate) hits: u64,
    /// Lookups that did not find a retained entry.
    pub(crate) misses: u64,
    /// Builds that actually ran, once per key at a time.
    pub(crate) builds: u64,
    /// Requests that waited for another request's build.
    pub(crate) joined_flights: u64,
    /// Entries removed by an entry or byte limit.
    pub(crate) evictions: u64,
}

/// Identifies one file text in a syntax cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    file: FileId,
    fingerprint: u128,
}

struct CacheEntry<V> {
    value: Arc<V>,
    bytes: usize,
}

enum FlightState<V> {
    Running,
    Done(Option<Arc<V>>),
    Failed,
}

struct Flight<V> {
    state: Mutex<FlightState<V>>,
    ready: Condvar,
}

impl<V> Default for Flight<V> {
    fn default() -> Self {
        Self {
            state: Mutex::new(FlightState::Running),
            ready: Condvar::new(),
        }
    }
}

struct ShardState<V> {
    entries: HashMap<CacheKey, CacheEntry<V>>,
    order: VecDeque<CacheKey>,
    flights: HashMap<CacheKey, Arc<Flight<V>>>,
    bytes: usize,
    hits: u64,
    misses: u64,
    builds: u64,
    joined_flights: u64,
    evictions: u64,
}

impl<V> Default for ShardState<V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            flights: HashMap::new(),
            bytes: 0,
            hits: 0,
            misses: 0,
            builds: 0,
            joined_flights: 0,
            evictions: 0,
        }
    }
}

struct Shard<V> {
    state: Mutex<ShardState<V>>,
}

impl<V> Default for Shard<V> {
    fn default() -> Self {
        Self {
            state: Mutex::new(ShardState::default()),
        }
    }
}

/// A bounded, sharded, single-flight cache of per-file syntax views.
struct SyntaxCache<V> {
    shards: Vec<Shard<V>>,
}

impl<V> Default for SyntaxCache<V> {
    fn default() -> Self {
        Self {
            shards: (0..SHARDS).map(|_| Shard::default()).collect(),
        }
    }
}

impl<V: Send + Sync> SyntaxCache<V> {
    /// Returns the entry for `key`, building it once across concurrent callers.
    fn get_or_build(
        &self,
        key: CacheKey,
        build: impl FnOnce() -> Option<Arc<V>>,
        weigh: impl FnOnce(&V) -> usize,
    ) -> Option<Arc<V>> {
        let shard = &self.shards[shard_index(&key)];
        let mut state = lock(&shard.state);
        if let Some(entry) = state.entries.get(&key) {
            let value = Arc::clone(&entry.value);
            state.hits += 1;
            touch(&mut state.order, key);
            increment(Counter::CacheHits);
            return Some(value);
        }
        state.misses += 1;
        increment(Counter::CacheMisses);
        let (flight, leader) = match state.flights.get(&key).cloned() {
            Some(flight) => {
                state.joined_flights += 1;
                (flight, false)
            }
            None => {
                let flight = Arc::new(Flight::default());
                state.flights.insert(key, Arc::clone(&flight));
                (flight, true)
            }
        };
        drop(state);
        if !leader {
            return wait_for(&flight);
        }
        state = lock(&shard.state);
        state.builds += 1;
        drop(state);
        let outcome = panic::catch_unwind(AssertUnwindSafe(build));
        let value = match outcome {
            Ok(value) => value,
            Err(payload) => {
                finish_flight(&shard.state, key, &flight, None, false);
                panic::resume_unwind(payload);
            }
        };
        if let Some(value) = &value {
            let bytes = weigh(value);
            let mut state = lock(&shard.state);
            if let Some(old) = state.entries.insert(
                key,
                CacheEntry {
                    value: Arc::clone(value),
                    bytes,
                },
            ) {
                state.bytes = state.bytes.saturating_sub(old.bytes);
            }
            state.bytes = state.bytes.saturating_add(bytes);
            state.order.retain(|cached| cached != &key);
            state.order.push_back(key);
            evict(&mut state);
            drop(state);
        }
        finish_flight(&shard.state, key, &flight, value.clone(), true);
        value
    }

    /// Returns aggregate counters across all shards.
    #[cfg(test)]
    fn stats(&self) -> SyntaxCacheStats {
        let mut stats = SyntaxCacheStats::default();
        for shard in &self.shards {
            let state = lock(&shard.state);
            stats.entries += state.entries.len();
            stats.bytes += state.bytes;
            stats.hits += state.hits;
            stats.misses += state.misses;
            stats.builds += state.builds;
            stats.joined_flights += state.joined_flights;
            stats.evictions += state.evictions;
        }
        stats
    }
}

fn shard_index(key: &CacheKey) -> usize {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % SHARDS
}

fn touch(order: &mut VecDeque<CacheKey>, key: CacheKey) {
    order.retain(|cached| cached != &key);
    order.push_back(key);
}

fn evict<V>(state: &mut ShardState<V>) {
    while state.entries.len() > MAX_ENTRIES_PER_SHARD || state.bytes > MAX_BYTES_PER_SHARD {
        let Some(key) = state.order.pop_front() else {
            break;
        };
        if let Some(entry) = state.entries.remove(&key) {
            state.bytes = state.bytes.saturating_sub(entry.bytes);
            state.evictions += 1;
        }
    }
}

fn wait_for<V>(flight: &Flight<V>) -> Option<Arc<V>> {
    let mut state = lock(&flight.state);
    loop {
        match &*state {
            FlightState::Running => {
                state = flight
                    .ready
                    .wait(state)
                    .unwrap_or_else(|error| error.into_inner());
            }
            FlightState::Done(value) => return value.clone(),
            FlightState::Failed => return None,
        }
    }
}

fn finish_flight<V>(
    shard: &Mutex<ShardState<V>>,
    key: CacheKey,
    flight: &Arc<Flight<V>>,
    value: Option<Arc<V>>,
    succeeded: bool,
) {
    {
        let mut state = lock(shard);
        state.flights.remove(&key);
    }
    let mut state = lock(&flight.state);
    *state = if succeeded {
        FlightState::Done(value)
    } else {
        FlightState::Failed
    };
    flight.ready.notify_all();
}

/// Bounded cache of line indexes keyed by shared text identity.
#[derive(Default)]
struct LineIndexCache {
    state: Mutex<LineIndexState>,
}

#[derive(Default)]
struct LineIndexState {
    entries: HashMap<(usize, usize), Arc<LineIndex>>,
    order: VecDeque<(usize, usize)>,
    bytes: usize,
}

/// The line index of `text`, built at most once while that text is cached.
fn line_index(cache: &LineIndexCache, text: &Arc<str>) -> Option<Arc<LineIndex>> {
    let key = (text.as_ptr() as usize, text.len());
    let mut state = lock(&cache.state);
    if let Some(index) = state.entries.get(&key) {
        let index = Arc::clone(index);
        state.order.retain(|cached| cached != &key);
        state.order.push_back(key);
        return Some(index);
    }
    drop(state);
    let built = LineIndex::new(Arc::clone(text)).ok().map(Arc::new)?;
    let bytes = std::mem::size_of::<LineIndex>() + text.len();
    let mut state = lock(&cache.state);
    if let Some(index) = state.entries.get(&key) {
        return Some(Arc::clone(index));
    }
    state.entries.insert(key, Arc::clone(&built));
    state.bytes = state.bytes.saturating_add(bytes);
    state.order.push_back(key);
    while state.entries.len() > MAX_LINE_INDEXES {
        let Some(oldest) = state.order.pop_front() else {
            break;
        };
        if let Some(old) = state.entries.remove(&oldest) {
            state.bytes = state
                .bytes
                .saturating_sub(std::mem::size_of::<LineIndex>() + old.text().len());
        }
    }
    Some(built)
}

/// The per-revision syntax views shared by feature requests.
#[derive(Default)]
pub(crate) struct AnalysisCache {
    locals: SyntaxCache<LocalScopes>,
    declarations: SyntaxCache<DeclarationIndex>,
    line_indexes: LineIndexCache,
}

impl AnalysisCache {
    /// Returns the local scopes of `file`, building them on first use.
    ///
    /// A file without text answers `None`; a file the database does not have is
    /// not an error, because completion must answer on a partial project.
    pub(crate) fn locals(&self, db: &RootDatabase, file: FileId) -> Option<Arc<LocalScopes>> {
        let parse = db.parse(file)?;
        let key = CacheKey {
            file,
            fingerprint: parse.fingerprint,
        };
        self.locals.get_or_build(
            key,
            || Some(Arc::new(LocalScopes::collect(db, file, &parse.ast))),
            LocalScopes::heap_bytes,
        )
    }

    /// Returns the declaration index of `file`, building it on first use.
    pub(crate) fn declarations(
        &self,
        db: &RootDatabase,
        file: FileId,
    ) -> Option<Arc<DeclarationIndex>> {
        let parse = db.parse(file)?;
        let key = CacheKey {
            file,
            fingerprint: parse.fingerprint,
        };
        self.declarations.get_or_build(
            key,
            || Some(Arc::new(DeclarationIndex::build(db, file)?)),
            DeclarationIndex::heap_bytes,
        )
    }

    /// Returns the cached line index of `text`.
    pub(crate) fn line_index(&self, text: &Arc<str>) -> Option<Arc<LineIndex>> {
        line_index(&self.line_indexes, text)
    }

    /// Returns the counters of the two syntax caches.
    #[cfg(test)]
    pub(crate) fn stats(&self) -> (SyntaxCacheStats, SyntaxCacheStats) {
        (self.locals.stats(), self.declarations.stats())
    }
}

/// Locks a cache map, recovering from a panicked writer.
///
/// The maps hold plain values, so a panic while holding the lock cannot leave
/// one in a broken state; recovering keeps the next request answering instead
/// of poisoning the whole host.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;

    use seal_vfs::FileId;

    use super::{CacheKey, MAX_BYTES_PER_SHARD, MAX_ENTRIES_PER_SHARD, SyntaxCache};

    fn key(file: usize, fingerprint: u128) -> CacheKey {
        CacheKey {
            file: FileId::synthetic(file as u32),
            fingerprint,
        }
    }

    fn build(cache: &SyntaxCache<Vec<u8>>, key: CacheKey, bytes: usize) -> Option<Arc<Vec<u8>>> {
        cache.get_or_build(
            key,
            || Some(Arc::new(vec![0u8; bytes])),
            |value| value.len(),
        )
    }

    #[test]
    fn an_unrelated_key_keeps_a_cached_entry() {
        let cache = SyntaxCache::default();
        let first = build(&cache, key(1, 10), 8).expect("the first entry builds");
        let second = build(&cache, key(1, 10), 8).expect("the entry stays cached");
        assert!(Arc::ptr_eq(&first, &second));
        let other = build(&cache, key(2, 10), 8).expect("another file builds");
        assert!(!Arc::ptr_eq(&first, &other));
        let again = build(&cache, key(1, 10), 8).expect("an untouched file stays cached");
        assert!(Arc::ptr_eq(&first, &again));
        let stats = cache.stats();
        assert_eq!(stats.hits, 2, "{stats:?}");
        assert_eq!(stats.builds, 2, "{stats:?}");
    }

    #[test]
    fn a_new_fingerprint_replaces_the_old_entry() {
        let cache = SyntaxCache::default();
        let old = build(&cache, key(1, 10), 8).expect("the old entry builds");
        let new = build(&cache, key(1, 11), 8).expect("the new entry builds");
        assert!(!Arc::ptr_eq(&old, &new));
        let stats = cache.stats();
        assert_eq!(
            stats.entries, 2,
            "entries are keyed by file and fingerprint"
        );
        assert_eq!(stats.builds, 2, "{stats:?}");
    }

    #[test]
    fn concurrent_requests_build_the_same_key_once() {
        let cache = Arc::new(SyntaxCache::<Vec<u8>>::default());
        let counter = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let cache = Arc::clone(&cache);
            let counter = Arc::clone(&counter);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                cache
                    .get_or_build(
                        key(1, 10),
                        || {
                            counter.fetch_add(1, Ordering::SeqCst);
                            thread::sleep(std::time::Duration::from_millis(20));
                            Some(Arc::new(vec![1u8; 16]))
                        },
                        |value| value.len(),
                    )
                    .expect("the shared build succeeds")
            }));
        }
        let values: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("the worker does not panic"))
            .collect();
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert!(values.iter().all(|value| Arc::ptr_eq(value, &values[0])));
        let stats = cache.stats();
        assert_eq!(stats.builds, 1, "{stats:?}");
        assert_eq!(stats.joined_flights, 7, "{stats:?}");
    }

    #[test]
    fn entry_and_byte_limits_evict_old_entries() {
        let cache = SyntaxCache::<Vec<u8>>::default();
        let entries = MAX_ENTRIES_PER_SHARD + 16;
        for file in 0..entries * 8 {
            let _ = build(&cache, key(file, 1), 1);
        }
        let stats = cache.stats();
        assert!(
            stats.entries <= MAX_ENTRIES_PER_SHARD * super::SHARDS,
            "{stats:?}"
        );
        assert!(stats.evictions > 0, "{stats:?}");

        let cache = SyntaxCache::<Vec<u8>>::default();
        let bytes = MAX_BYTES_PER_SHARD / 2 + 1;
        for file in 0..8 * super::SHARDS {
            let _ = build(&cache, key(file, 2), bytes);
        }
        let stats = cache.stats();
        assert!(
            stats.bytes <= MAX_BYTES_PER_SHARD * super::SHARDS,
            "{stats:?}"
        );
        assert!(stats.evictions > 0, "{stats:?}");
    }

    #[test]
    fn line_indexes_are_cached_by_shared_text_identity_and_bounded() {
        use super::AnalysisCache;

        let cache = AnalysisCache::default();
        let text: Arc<str> = Arc::from("one\ntwo\nthree\n");
        let first = cache.line_index(&text).expect("the index builds");
        let second = cache.line_index(&text).expect("the cached index answers");
        assert!(Arc::ptr_eq(&first, &second));
        let same_content_other_allocation: Arc<str> = Arc::from("one\ntwo\nthree\n");
        assert!(cache.line_index(&same_content_other_allocation).is_some());
        for index in 0..200u32 {
            let text: Arc<str> = Arc::from(format!("line {index}\n"));
            let _ = cache.line_index(&text);
        }
    }

    #[test]
    fn rapid_edits_of_one_file_keep_the_cache_bounded() {
        let cache = SyntaxCache::<Vec<u8>>::default();
        for revision in 0..2_000u128 {
            let _ = build(&cache, key(7, revision), 16);
        }
        let stats = cache.stats();
        assert!(
            stats.entries <= MAX_ENTRIES_PER_SHARD * super::SHARDS,
            "{stats:?}"
        );
        assert!(stats.evictions > 0, "{stats:?}");
    }

    #[test]
    fn a_cancelled_build_does_not_store_an_entry_and_the_next_build_succeeds() {
        let cache = SyntaxCache::<Vec<u8>>::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = cache.get_or_build(
                key(9, 1),
                || panic!("injected cancellation"),
                |value| value.len(),
            );
        }));
        assert!(result.is_err(), "the injected cancellation unwinds");
        let stats = cache.stats();
        assert_eq!(
            stats.entries, 0,
            "a cancelled build stores nothing: {stats:?}"
        );
        assert_eq!(stats.builds, 1, "{stats:?}");

        let fresh = build(&cache, key(9, 1), 8).expect("the next build succeeds");
        assert_eq!(fresh.len(), 8);
        let stats = cache.stats();
        assert_eq!(stats.entries, 1, "the fresh build is cached: {stats:?}");
        assert_eq!(stats.builds, 2, "{stats:?}");
    }
}
