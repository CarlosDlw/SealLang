//! The shared sharded cache of compact semantic values.
//!
//! Entries are keyed by file identity plus content and package-cluster stamps,
//! so an entry survives a revision that does not change its inputs. Each shard
//! owns a small lock, an approximate CLOCK replacement ring, and single-flight
//! slots so identical concurrent builds run once. Accounting and counters are
//! atomics, so statistics never lock a query path.
//!
//! The byte size is an estimate of the retained strings, keys, and vectors; it
//! exists to keep a pathological package from pinning unbounded memory, not to
//! match an allocator's exact bookkeeping.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use seal_metrics::Counter;
use seal_vfs::{FileId, TextRange};

use super::{
    CallFacts, DeclKey, ExpressionFacts, FileSemantics, GenericArgumentFacts, ItemFacts,
    LocalFacts, MemberFacts, MethodFacts, PackageSemantics, ReturnFacts, SemanticSnapshot,
    SignatureFacts, SignatureParameterFacts,
};

/// Number of cache shards.
const SHARDS: usize = 16;

/// The default number of cached file snapshots.
const FILE_CAPACITY: usize = 16;

/// The default number of cached package facts.
const PACKAGE_CAPACITY: usize = 8;

/// The default number of cached rendered constant values.
const VALUE_CAPACITY: usize = 8;

/// The accounted bytes all cached values may retain.
const BYTE_CAPACITY: usize = 32 * 1024 * 1024;

/// Version of the feature semantics and cache encoding.
const CACHE_VERSION: u32 = 1;

/// The observable size and counter state of a [`SemanticCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticCacheStats {
    /// The number of file snapshots currently retained.
    pub files: usize,
    /// The number of package fact sets currently retained.
    pub packages: usize,
    /// The number of rendered constant values currently retained.
    pub values: usize,
    /// The accounted bytes of all retained values.
    pub bytes: usize,
    /// The number of lookups that found a value.
    pub hits: u64,
    /// The number of lookups that did not find a value.
    pub misses: u64,
    /// The number of builds that actually ran.
    pub builds: u64,
    /// The number of requests that joined another request's build.
    pub joined_flights: u64,
    /// The number of entries removed by an entry or byte limit.
    pub evictions: u64,
}

/// Content and model stamps that identify one cache entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SemanticStamp {
    /// Fingerprint of the file's text.
    pub(crate) file: u128,
    /// Fingerprint of the package dependency cluster's files and model.
    pub(crate) cluster: u128,
}

impl SemanticStamp {
    /// Builds a stamp from a file fingerprint and a package cluster fingerprint.
    pub(crate) const fn new(file: u128, cluster: u128) -> Self {
        Self { file, cluster }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CacheKind {
    File,
    Package,
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CacheKey {
    File {
        file: FileId,
        file_stamp: u128,
        cluster: u128,
        version: u32,
    },
    Package {
        package: usize,
        cluster: u128,
        version: u32,
    },
    Value {
        file: FileId,
        key: DeclKey,
        file_stamp: u128,
        cluster: u128,
        version: u32,
    },
}

#[derive(Clone, Debug)]
enum CacheValue {
    File(Arc<SemanticSnapshot>),
    Package(Arc<PackageSemantics>),
    Value(Arc<String>),
}

impl CacheValue {
    fn kind(&self) -> CacheKind {
        match self {
            Self::File(_) => CacheKind::File,
            Self::Package(_) => CacheKind::Package,
            Self::Value(_) => CacheKind::Value,
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::File(value) => snapshot_size(value),
            Self::Package(value) => package_size(value),
            Self::Value(value) => std::mem::size_of::<String>() + value.capacity(),
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    value: CacheValue,
    bytes: usize,
    referenced: bool,
}

#[derive(Clone, Debug, Default)]
enum FlightState {
    #[default]
    Running,
    Done(Option<CacheValue>),
    Failed,
}

#[derive(Debug, Default)]
struct Flight {
    state: Mutex<FlightState>,
    ready: Condvar,
}

#[derive(Debug, Default)]
struct ShardState {
    entries: HashMap<CacheKey, Entry>,
    ring: VecDeque<CacheKey>,
    flights: HashMap<CacheKey, Arc<Flight>>,
}

#[derive(Debug, Default)]
struct Shard {
    state: Mutex<ShardState>,
}

#[derive(Debug, Default)]
struct Shared {
    bytes: AtomicUsize,
    files: AtomicUsize,
    packages: AtomicUsize,
    values: AtomicUsize,
    hits: AtomicU64,
    misses: AtomicU64,
    builds: AtomicU64,
    joined_flights: AtomicU64,
    evictions: AtomicU64,
}

impl Shared {
    fn add(&self, kind: CacheKind, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        self.kind_count(kind).fetch_add(1, Ordering::Relaxed);
    }

    fn remove(&self, kind: CacheKind, bytes: usize, evicted: bool) {
        self.bytes.fetch_sub(bytes, Ordering::Relaxed);
        self.kind_count(kind).fetch_sub(1, Ordering::Relaxed);
        if evicted {
            self.evictions.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn kind_count(&self, kind: CacheKind) -> &AtomicUsize {
        match kind {
            CacheKind::File => &self.files,
            CacheKind::Package => &self.packages,
            CacheKind::Value => &self.values,
        }
    }
}

/// A bounded, sharded, stamped cache of semantic values.
#[derive(Debug)]
pub struct SemanticCache {
    shared: Arc<Shared>,
    shards: Vec<Shard>,
}

impl Default for SemanticCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SemanticCache {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
            shards: (0..SHARDS).map(|_| Shard::default()).collect(),
        }
    }

    /// Returns the current counters without locking any shard.
    pub fn stats(&self) -> SemanticCacheStats {
        SemanticCacheStats {
            files: self.shared.files.load(Ordering::Relaxed),
            packages: self.shared.packages.load(Ordering::Relaxed),
            values: self.shared.values.load(Ordering::Relaxed),
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            hits: self.shared.hits.load(Ordering::Relaxed),
            misses: self.shared.misses.load(Ordering::Relaxed),
            builds: self.shared.builds.load(Ordering::Relaxed),
            joined_flights: self.shared.joined_flights.load(Ordering::Relaxed),
            evictions: self.shared.evictions.load(Ordering::Relaxed),
        }
    }

    /// Looks up a cached file snapshot and records the hit.
    #[cfg(test)]
    pub(crate) fn file(&self, file: FileId, stamp: SemanticStamp) -> Option<Arc<SemanticSnapshot>> {
        let key = file_key(file, stamp);
        let value = self.lookup(key, CacheKind::File)?;
        match value {
            CacheValue::File(value) => Some(value),
            _ => None,
        }
    }

    /// Inserts a file snapshot without a single-flight wait.
    #[cfg(test)]
    pub(crate) fn insert_file(
        &self,
        file: FileId,
        stamp: SemanticStamp,
        value: Arc<SemanticSnapshot>,
    ) {
        self.insert(file_key(file, stamp), CacheValue::File(value));
    }

    /// Looks up cached package facts and records the hit.
    #[cfg(test)]
    pub(crate) fn package(
        &self,
        package: usize,
        stamp: SemanticStamp,
    ) -> Option<Arc<PackageSemantics>> {
        let key = package_key(package, stamp);
        let value = self.lookup(key, CacheKind::Package)?;
        match value {
            CacheValue::Package(value) => Some(value),
            _ => None,
        }
    }

    /// Inserts package facts without a single-flight wait.
    #[cfg(test)]
    pub(crate) fn insert_package(
        &self,
        package: usize,
        stamp: SemanticStamp,
        value: Arc<PackageSemantics>,
    ) {
        self.insert(package_key(package, stamp), CacheValue::Package(value));
    }

    /// Looks up a rendered value and records the hit.
    #[cfg(test)]
    pub(crate) fn value(
        &self,
        file: FileId,
        key: DeclKey,
        stamp: SemanticStamp,
    ) -> Option<Arc<String>> {
        let cache_key = value_key(file, key, stamp);
        let value = self.lookup(cache_key, CacheKind::Value)?;
        match value {
            CacheValue::Value(value) => Some(value),
            _ => None,
        }
    }

    /// Inserts a rendered value without a single-flight wait.
    #[cfg(test)]
    pub(crate) fn insert_value(
        &self,
        file: FileId,
        key: DeclKey,
        stamp: SemanticStamp,
        value: String,
    ) {
        self.insert(
            value_key(file, key, stamp),
            CacheValue::Value(Arc::new(value)),
        );
    }

    /// Builds a file snapshot once across concurrent identical callers.
    pub(crate) fn get_or_build_file(
        &self,
        file: FileId,
        stamp: SemanticStamp,
        build: impl FnOnce() -> Option<Arc<SemanticSnapshot>>,
    ) -> Option<Arc<SemanticSnapshot>> {
        self.get_or_build(
            file_key(file, stamp),
            CacheKind::File,
            |value| match value {
                CacheValue::File(value) => Some(Arc::clone(value)),
                _ => None,
            },
            CacheValue::File,
            build,
        )
    }

    /// Builds package facts once across concurrent identical callers.
    pub(crate) fn get_or_build_package(
        &self,
        package: usize,
        stamp: SemanticStamp,
        build: impl FnOnce() -> Option<Arc<PackageSemantics>>,
    ) -> Option<Arc<PackageSemantics>> {
        self.get_or_build(
            package_key(package, stamp),
            CacheKind::Package,
            |value| match value {
                CacheValue::Package(value) => Some(Arc::clone(value)),
                _ => None,
            },
            CacheValue::Package,
            build,
        )
    }

    /// Builds a rendered value once across concurrent identical callers.
    pub(crate) fn get_or_build_value(
        &self,
        file: FileId,
        key: DeclKey,
        stamp: SemanticStamp,
        build: impl FnOnce() -> Arc<String>,
    ) -> Option<Arc<String>> {
        self.get_or_build(
            value_key(file, key, stamp),
            CacheKind::Value,
            |value| match value {
                CacheValue::Value(value) => Some(Arc::clone(value)),
                _ => None,
            },
            CacheValue::Value,
            || Some(build()),
        )
    }

    #[cfg(test)]
    fn lookup(&self, key: CacheKey, kind: CacheKind) -> Option<CacheValue> {
        let shard = &self.shards[shard_index(&key)];
        let mut state = lock(&shard.state);
        let Some(entry) = state.entries.get_mut(&key) else {
            drop(state);
            self.shared.misses.fetch_add(1, Ordering::Relaxed);
            seal_metrics::increment(Counter::CacheMisses);
            return None;
        };
        if entry.value.kind() != kind {
            return None;
        }
        entry.referenced = true;
        let value = entry.value.clone();
        drop(state);
        self.shared.hits.fetch_add(1, Ordering::Relaxed);
        seal_metrics::increment(Counter::CacheHits);
        Some(value)
    }

    #[cfg(test)]
    fn insert(&self, key: CacheKey, value: CacheValue) {
        let index = shard_index(&key);
        let kind = value.kind();
        let bytes = value.bytes();
        {
            let shard = &self.shards[index];
            let mut state = lock(&shard.state);
            match state.entries.get_mut(&key) {
                Some(entry) => {
                    let old_bytes = std::mem::replace(&mut entry.bytes, bytes);
                    entry.value = value;
                    entry.referenced = true;
                    drop(state);
                    if bytes >= old_bytes {
                        self.shared
                            .bytes
                            .fetch_add(bytes - old_bytes, Ordering::Relaxed);
                    } else {
                        self.shared
                            .bytes
                            .fetch_sub(old_bytes - bytes, Ordering::Relaxed);
                    }
                }
                None => {
                    state.entries.insert(
                        key,
                        Entry {
                            value,
                            bytes,
                            referenced: true,
                        },
                    );
                    state.ring.push_back(key);
                    drop(state);
                    self.shared.add(kind, bytes);
                }
            }
        }
        self.evict_until_within(index, Some(key));
    }

    fn get_or_build<T>(
        &self,
        key: CacheKey,
        kind: CacheKind,
        extract: impl Fn(&CacheValue) -> Option<T>,
        wrap: impl FnOnce(T) -> CacheValue,
        build: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        let index = shard_index(&key);
        let shard = &self.shards[index];
        let flight = loop {
            let mut state = lock(&shard.state);
            if let Some(entry) = state.entries.get_mut(&key) {
                if entry.value.kind() == kind {
                    entry.referenced = true;
                    let value = entry.value.clone();
                    drop(state);
                    self.shared.hits.fetch_add(1, Ordering::Relaxed);
                    seal_metrics::increment(Counter::CacheHits);
                    return extract(&value);
                }
            }
            self.shared.misses.fetch_add(1, Ordering::Relaxed);
            seal_metrics::increment(Counter::CacheMisses);
            if let Some(flight) = state.flights.get(&key).cloned() {
                self.shared.joined_flights.fetch_add(1, Ordering::Relaxed);
                drop(state);
                match wait_for(&flight) {
                    WaitOutcome::Done(Some(value)) => return extract(&value),
                    WaitOutcome::Done(None) => return None,
                    WaitOutcome::Retry => continue,
                }
            }
            let flight = Arc::new(Flight::default());
            state.flights.insert(key, Arc::clone(&flight));
            break flight;
        };
        self.shared.builds.fetch_add(1, Ordering::Relaxed);
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| build().map(wrap)));
        let built = match outcome {
            Ok(value) => value,
            Err(payload) => {
                finish_flight(&shard.state, &key, &flight, None, false);
                panic::resume_unwind(payload);
            }
        };
        let result = built.as_ref().and_then(extract);
        match &built {
            Some(value) => {
                let bytes = value.bytes();
                {
                    let mut state = lock(&shard.state);
                    state.entries.insert(
                        key,
                        Entry {
                            value: value.clone(),
                            bytes,
                            referenced: true,
                        },
                    );
                    state.ring.push_back(key);
                }
                self.shared.add(kind, bytes);
                finish_flight(&shard.state, &key, &flight, Some(value.clone()), true);
            }
            None => finish_flight(&shard.state, &key, &flight, None, true),
        }
        if built.is_some() {
            self.evict_until_within(index, Some(key));
        }
        result
    }

    fn evict_until_within(&self, start: usize, protected: Option<CacheKey>) {
        loop {
            let want = if self.shared.files.load(Ordering::Relaxed) > FILE_CAPACITY {
                Some(CacheKind::File)
            } else if self.shared.packages.load(Ordering::Relaxed) > PACKAGE_CAPACITY {
                Some(CacheKind::Package)
            } else if self.shared.values.load(Ordering::Relaxed) > VALUE_CAPACITY {
                Some(CacheKind::Value)
            } else if self.shared.bytes.load(Ordering::Relaxed) > BYTE_CAPACITY {
                None
            } else {
                break;
            };
            if !self.evict_one(start, want, protected) && !self.evict_one(start, want, None) {
                break;
            }
        }
    }

    fn evict_one(
        &self,
        start: usize,
        want: Option<CacheKind>,
        protected: Option<CacheKey>,
    ) -> bool {
        for allow_referenced in [false, true] {
            for offset in 0..SHARDS {
                let shard = &self.shards[(start + offset) % SHARDS];
                let mut state = lock(&shard.state);
                let Some((kind, bytes)) = evict_from(&mut state, want, allow_referenced, protected)
                else {
                    continue;
                };
                drop(state);
                self.shared.remove(kind, bytes, true);
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Debug)]
enum WaitOutcome {
    Done(Option<CacheValue>),
    Retry,
}

fn wait_for(flight: &Flight) -> WaitOutcome {
    let mut state = lock(&flight.state);
    loop {
        match &*state {
            FlightState::Running => {
                state = flight
                    .ready
                    .wait(state)
                    .unwrap_or_else(|error| error.into_inner());
            }
            FlightState::Done(value) => return WaitOutcome::Done(value.clone()),
            FlightState::Failed => return WaitOutcome::Retry,
        }
    }
}

fn finish_flight(
    shard: &Mutex<ShardState>,
    key: &CacheKey,
    flight: &Arc<Flight>,
    value: Option<CacheValue>,
    succeeded: bool,
) {
    {
        let mut state = lock(shard);
        state.flights.remove(key);
    }
    let mut state = lock(&flight.state);
    *state = if succeeded {
        FlightState::Done(value)
    } else {
        FlightState::Failed
    };
    flight.ready.notify_all();
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn shard_index(key: &CacheKey) -> usize {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % SHARDS
}

fn file_key(file: FileId, stamp: SemanticStamp) -> CacheKey {
    CacheKey::File {
        file,
        file_stamp: stamp.file,
        cluster: stamp.cluster,
        version: CACHE_VERSION,
    }
}

fn package_key(package: usize, stamp: SemanticStamp) -> CacheKey {
    CacheKey::Package {
        package,
        cluster: stamp.cluster,
        version: CACHE_VERSION,
    }
}

fn value_key(file: FileId, key: DeclKey, stamp: SemanticStamp) -> CacheKey {
    CacheKey::Value {
        file,
        key,
        file_stamp: stamp.file,
        cluster: stamp.cluster,
        version: CACHE_VERSION,
    }
}

fn evict_from(
    state: &mut ShardState,
    want: Option<CacheKind>,
    allow_referenced: bool,
    protected: Option<CacheKey>,
) -> Option<(CacheKind, usize)> {
    let rotations = state.ring.len();
    for _ in 0..rotations {
        let key = state.ring.pop_front()?;
        let Some(entry) = state.entries.get_mut(&key) else {
            continue;
        };
        if Some(key) == protected {
            state.ring.push_back(key);
            continue;
        }
        if entry.referenced && !allow_referenced {
            entry.referenced = false;
            state.ring.push_back(key);
            continue;
        }
        if let Some(want) = want
            && entry.value.kind() != want
        {
            state.ring.push_back(key);
            continue;
        }
        let entry = state.entries.remove(&key)?;
        return Some((entry.value.kind(), entry.bytes));
    }
    None
}

fn snapshot_size(snapshot: &SemanticSnapshot) -> usize {
    // The package is accounted by its own cache entry. Counting it here too
    // would multiply a large package by every cached file snapshot.
    std::mem::size_of::<SemanticSnapshot>() + file_size(&snapshot.file)
}

fn package_size(package: &PackageSemantics) -> usize {
    std::mem::size_of::<PackageSemantics>()
        + package
            .items()
            .map(|(key, facts)| {
                std::mem::size_of_val(key) + std::mem::size_of_val(facts) + item_size(facts)
            })
            .sum::<usize>()
}

fn callable_size(callable: &SignatureFacts) -> usize {
    std::mem::size_of::<SignatureFacts>()
        + callable.header.capacity()
        + callable
            .parameters
            .iter()
            .map(|parameter| {
                std::mem::size_of::<SignatureParameterFacts>()
                    + parameter.name.as_ref().map_or(0, String::capacity)
                    + parameter.ty.capacity()
            })
            .sum::<usize>()
        + callable.return_ty.as_ref().map_or(0, String::capacity)
}

fn item_size(facts: &ItemFacts) -> usize {
    facts.name.capacity()
        + facts.signature.as_ref().map_or(0, String::capacity)
        + facts.callable.as_ref().map_or(0, callable_size)
        + facts.return_ty.as_ref().map_or(0, String::capacity)
        + facts.ty.as_ref().map_or(0, String::capacity)
        + facts
            .generics
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts.members.iter().map(member_size).sum::<usize>()
        + facts.cfg.as_ref().map_or(0, String::capacity)
        + facts.deprecation.as_ref().map_or(0, deprecation_size)
        + facts
            .traits
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts
            .supertraits
            .iter()
            .map(|value| value.capacity())
            .sum::<usize>()
        + facts.deref_target.as_ref().map_or(0, String::capacity)
}

fn member_size(member: &MemberFacts) -> usize {
    std::mem::size_of::<MemberFacts>()
        + member.name.capacity()
        + member.ty.as_ref().map_or(0, String::capacity)
        + member.signature.as_ref().map_or(0, String::capacity)
        + member.callable.as_ref().map_or(0, callable_size)
        + member.cfg.as_ref().map_or(0, String::capacity)
        + member.deprecation.as_ref().map_or(0, deprecation_size)
        + member.return_ty.as_ref().map_or(0, String::capacity)
        + member
            .params
            .iter()
            .map(|param| param.name.capacity() + param.ty.capacity())
            .sum::<usize>()
        + member.generics.iter().map(String::capacity).sum::<usize>()
        + member.fields.iter().map(member_size).sum::<usize>()
}

fn deprecation_size(deprecation: &super::DeprecationFacts) -> usize {
    std::mem::size_of::<super::DeprecationFacts>()
        + deprecation.since.capacity()
        + deprecation.note.as_ref().map_or(0, String::capacity)
        + deprecation.replacement.as_ref().map_or(0, String::capacity)
}

fn file_size(file: &FileSemantics) -> usize {
    std::mem::size_of::<FileSemantics>()
        + file.methods().iter().map(method_size).sum::<usize>()
        + file
            .fields()
            .iter()
            .map(|field| field.name.capacity() + field.owner.capacity() + field.ty.capacity())
            .sum::<usize>()
        + file
            .variants()
            .iter()
            .map(|variant| variant.name.capacity())
            .sum::<usize>()
        + file.calls().iter().map(call_size).sum::<usize>()
        + file.locals().iter().map(local_size).sum::<usize>()
        + file
            .pattern_hints()
            .iter()
            .map(|hint| std::mem::size_of::<super::PatternHintFacts>() + hint.ty.capacity())
            .sum::<usize>()
        + file.returns().iter().map(return_size).sum::<usize>()
        + file
            .expressions()
            .iter()
            .map(expression_size)
            .sum::<usize>()
}

fn method_size(method: &MethodFacts) -> usize {
    std::mem::size_of::<MethodFacts>()
        + method.name.capacity()
        + method.receiver.as_ref().map_or(0, String::capacity)
        + method.arguments.iter().map(String::capacity).sum::<usize>()
        + method.return_ty.as_ref().map_or(0, String::capacity)
        + method
            .substitutions
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + method
            .parameter_names
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + method.argument_ranges.capacity() * std::mem::size_of::<TextRange>()
        + method
            .generic_arguments
            .iter()
            .map(generic_argument_size)
            .sum::<usize>()
}

fn call_size(call: &CallFacts) -> usize {
    std::mem::size_of::<CallFacts>()
        + call.name.capacity()
        + call.arguments.iter().map(String::capacity).sum::<usize>()
        + call.return_ty.as_ref().map_or(0, String::capacity)
        + call
            .substitutions
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + call
            .parameter_names
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + call.argument_ranges.capacity() * std::mem::size_of::<TextRange>()
        + call
            .generic_arguments
            .iter()
            .map(generic_argument_size)
            .sum::<usize>()
}

fn generic_argument_size(argument: &GenericArgumentFacts) -> usize {
    std::mem::size_of::<GenericArgumentFacts>()
        + argument.parameter.capacity()
        + argument.ty.capacity()
}

fn return_size(fact: &ReturnFacts) -> usize {
    std::mem::size_of::<ReturnFacts>() + fact.ty.as_ref().map_or(0, String::capacity)
}

fn local_size(local: &LocalFacts) -> usize {
    std::mem::size_of::<LocalFacts>()
        + local.name.capacity()
        + local.scope.capacity()
        + local.ty.as_ref().map_or(0, String::capacity)
        + local.callable.as_ref().map_or(0, callable_size)
        + local.declared_ty.as_ref().map_or(0, String::capacity)
        + local.uses.capacity() * std::mem::size_of::<TextRange>()
}

fn expression_size(expression: &ExpressionFacts) -> usize {
    std::mem::size_of::<ExpressionFacts>()
        + expression.ty.as_ref().map_or(0, String::capacity)
        + expression.callable.as_ref().map_or(0, callable_size)
        + expression.cast_from.as_ref().map_or(0, String::capacity)
        + expression.literal.as_ref().map_or(0, String::capacity)
        + expression.operation.as_ref().map_or(0, String::capacity)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_symbol::Interner;
    use seal_vfs::{Change, ChangeBatch, FileId, TextRange, Vfs, VfsPath};

    use super::{BYTE_CAPACITY, FILE_CAPACITY, PACKAGE_CAPACITY, SemanticCache, SemanticStamp};
    use crate::semantic::{
        DeclKey, FileSemantics, ItemKey, PackageSemantics, ReturnFacts, ReturnKind,
        SemanticSnapshot,
    };

    fn stamp() -> SemanticStamp {
        SemanticStamp::new(0x11, 0x22)
    }

    fn files(count: usize) -> Vec<FileId> {
        let vfs = Vfs::new();
        let mut batch = ChangeBatch::new();
        let mut paths = Vec::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/ws/cache{index}.sl")).expect("path parses");
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("func main() {}"),
                version: 1,
            });
            paths.push(path);
        }
        let change = vfs.apply(&batch);
        paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the file exists"))
            .collect()
    }

    #[test]
    fn file_and_package_counts_evict_to_their_capacities() {
        let cache = SemanticCache::new();
        for file in files(50) {
            cache.insert_file(file, stamp(), Arc::new(SemanticSnapshot::empty()));
        }
        let stats = cache.stats();
        assert_eq!(stats.files, FILE_CAPACITY, "{stats:?}");
        assert!(stats.bytes > 0);
        assert_eq!(stats.evictions, 50 - FILE_CAPACITY as u64, "{stats:?}");

        for package in 0..50 {
            cache.insert_package(package, stamp(), Arc::new(PackageSemantics::default()));
        }
        let stats = cache.stats();
        assert_eq!(stats.packages, PACKAGE_CAPACITY, "{stats:?}");
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
    }

    #[test]
    fn entries_are_scoped_by_file_and_cluster_stamps() {
        let cache = SemanticCache::new();
        let file = files(1)[0];
        let old = SemanticStamp::new(0x11, 0x22);
        let new = SemanticStamp::new(0x11, 0x33);
        cache.insert_file(file, old, Arc::new(SemanticSnapshot::empty()));
        cache.insert_package(0, old, Arc::new(PackageSemantics::default()));
        assert!(cache.file(file, old).is_some());
        assert!(cache.file(file, new).is_none());
        assert!(cache.package(0, old).is_some());
        assert!(cache.package(0, new).is_none());
        cache.insert_file(file, new, Arc::new(SemanticSnapshot::empty()));
        assert!(
            cache.file(file, old).is_some(),
            "the old stamp stays cached"
        );
        assert!(cache.file(file, new).is_some());
        let stats = cache.stats();
        assert_eq!(stats.files, 2, "{stats:?}");
        assert_eq!(stats.packages, 1, "{stats:?}");
        assert!(stats.hits >= 3, "{stats:?}");
        assert!(stats.misses >= 2, "{stats:?}");
    }

    #[test]
    fn identical_concurrent_builds_run_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, mpsc};
        use std::thread;

        let cache = Arc::new(SemanticCache::new());
        let file = files(1)[0];
        let builds = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let leader = {
            let cache = Arc::clone(&cache);
            let builds = Arc::clone(&builds);
            thread::spawn(move || {
                cache
                    .get_or_build_file(file, stamp(), || {
                        builds.fetch_add(1, Ordering::SeqCst);
                        started_tx.send(()).expect("the leader signals start");
                        release_rx.recv().expect("the leader waits for release");
                        Some(Arc::new(SemanticSnapshot::empty()))
                    })
                    .is_some()
            })
        };
        started_rx.recv().expect("the leader started");
        let waiters: Vec<_> = (0..4)
            .map(|_| {
                let cache = Arc::clone(&cache);
                let builds = Arc::clone(&builds);
                thread::spawn(move || {
                    cache
                        .get_or_build_file(file, stamp(), || {
                            builds.fetch_add(1, Ordering::SeqCst);
                            Some(Arc::new(SemanticSnapshot::empty()))
                        })
                        .is_some()
                })
            })
            .collect();
        while cache.stats().joined_flights < 4 {
            thread::yield_now();
        }
        release_tx.send(()).expect("the leader resumes");
        assert!(leader.join().expect("the leader finishes"));
        for waiter in waiters {
            assert!(waiter.join().expect("a waiter finishes"));
        }
        let stats = cache.stats();
        assert_eq!(builds.load(Ordering::SeqCst), 1, "{stats:?}");
        assert_eq!(stats.builds, 1, "{stats:?}");
        assert_eq!(stats.joined_flights, 4, "{stats:?}");
        assert_eq!(stats.files, 1, "{stats:?}");
    }

    #[test]
    fn a_failed_build_is_not_cached_and_a_waiter_retries() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, mpsc};
        use std::thread;

        let cache = Arc::new(SemanticCache::new());
        let file = files(1)[0];
        let builds = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (abort_tx, abort_rx) = mpsc::channel();
        let leader = {
            let cache = Arc::clone(&cache);
            let builds = Arc::clone(&builds);
            thread::spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    cache.get_or_build_file(file, stamp(), || {
                        builds.fetch_add(1, Ordering::SeqCst);
                        started_tx.send(()).expect("the leader signals start");
                        abort_rx.recv().expect("the leader waits for abort");
                        panic!("cancelled revision");
                    })
                }))
                .is_err()
            })
        };
        started_rx.recv().expect("the leader started");
        let waiter = {
            let cache = Arc::clone(&cache);
            let builds = Arc::clone(&builds);
            thread::spawn(move || {
                cache
                    .get_or_build_file(file, stamp(), || {
                        builds.fetch_add(1, Ordering::SeqCst);
                        Some(Arc::new(SemanticSnapshot::empty()))
                    })
                    .is_some()
            })
        };
        while cache.stats().joined_flights < 1 {
            thread::yield_now();
        }
        abort_tx.send(()).expect("the leader aborts");
        assert!(leader.join().expect("the leader finish is caught"));
        assert!(waiter.join().expect("the waiter finishes"));
        let stats = cache.stats();
        assert_eq!(builds.load(Ordering::SeqCst), 2, "{stats:?}");
        assert_eq!(stats.files, 1, "{stats:?}");
        assert_eq!(stats.builds, 2, "{stats:?}");
    }

    #[test]
    fn fact_bytes_cover_new_vectors_and_strings() {
        let cache = SemanticCache::new();
        let ids = files(8);
        let text = "x".repeat(5 * 1024 * 1024);
        for file in &ids {
            let fact = ReturnFacts {
                range: TextRange::new(0, 1),
                position: 0,
                ty: Some(text.clone()),
                ty_key: None,
                declared: false,
                kind: ReturnKind::Function,
                generated: false,
            };
            let snapshot = SemanticSnapshot {
                package: Arc::new(PackageSemantics::default()),
                file: Arc::new(FileSemantics::test_with_returns(vec![fact])),
            };
            cache.insert_file(*file, stamp(), Arc::new(snapshot));
        }
        let stats = cache.stats();
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
        assert!(stats.files < ids.len(), "{stats:?}");
        let retained = ids
            .iter()
            .filter(|file| cache.file(**file, stamp()).is_some())
            .count();
        assert!(retained < ids.len(), "{retained} entries retained");
        assert!(cache.file(*ids.last().expect("a file"), stamp()).is_some());
    }

    #[test]
    fn byte_capacity_evicts_values_until_within_bound() {
        let cache = SemanticCache::new();
        let file = files(1)[0];
        let interner = Interner::new();
        let keys: Vec<DeclKey> = (0..8)
            .map(|ordinal| {
                DeclKey::from_item(ItemKey {
                    file,
                    kind: seal_def::DefKind::Const,
                    name: interner.intern(&format!("VALUE_{ordinal}")),
                    ordinal,
                })
            })
            .collect();
        let value = "x".repeat(5 * 1024 * 1024);
        for key in &keys {
            cache.insert_value(file, *key, stamp(), value.clone());
        }
        let stats = cache.stats();
        assert!(stats.bytes <= BYTE_CAPACITY, "{stats:?}");
        let retained = keys
            .iter()
            .filter(|key| cache.value(file, **key, stamp()).is_some())
            .count();
        assert!(retained < keys.len(), "{retained} values retained");
        assert_eq!(
            cache
                .value(file, keys[7], stamp())
                .as_deref()
                .map(String::as_str),
            Some(value.as_str())
        );
    }
}
