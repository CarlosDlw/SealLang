//! The memoizing, revisioned query database.
//!
//! # Retained memory
//!
//! Memoized values can hold large arenas, so the table also carries a policy:
//! [`QueryDb::query_with_retained`] declares the bytes a value keeps alive, and
//! [`QueryDb::set_retained_budget`] bounds the total. Pressure removes the
//! least-recently-used weighted record, never the key being inserted, and never a
//! record whose caller declared no weight. Eviction is invisible in the result:
//! the computation is pure, so a later request recomputes the same value and the
//! same fingerprint.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use seal_hash::{Fingerprint, StableHasher};

use crate::error::QueryError;
use crate::key::{InputId, InputKind, QueryKey, QueryKind};
use crate::output::{QueryOutcome, QueryOutput};
use crate::revision::{Dependency, InputStamp, QueryStamp, Revision};

thread_local! {
    static ACTIVE: RefCell<Vec<QueryKey>> = const { RefCell::new(Vec::new()) };
}

struct InputRecord {
    stamp: InputStamp,
    bytes: Arc<[u8]>,
}

struct QueryRecord {
    value: Arc<dyn Any + Send + Sync>,
    fingerprint: Fingerprint,
    dependencies: Vec<Dependency>,
    changed_at: Revision,
    /// Bytes the caller declared this value keeps alive while resident.
    ///
    /// Zero means the caller declared no weight: such a record is never
    /// evicted, because reserving memory for a size nobody measured would make
    /// the policy guess.
    retained: u64,
    /// Monotonic recency stamp, larger for a more recent use.
    ///
    /// The stamp is a counter, never a clock: eviction order has to be a
    /// property of the request sequence, not of the machine's speed.
    last_used: u64,
}

#[derive(Default)]
struct Inner {
    inputs: Vec<InputRecord>,
    input_ids: HashMap<(InputKind, String), InputId>,
    queries: HashMap<QueryKey, QueryRecord>,
    revision: Revision,
    stats: QueryStats,
    /// Bytes retained by the resident weighted records.
    resident: u64,
    /// Recency stamps handed out so far; every stamp is unique.
    clock: u64,
    /// Bytes of weighted records the table may retain.
    ///
    /// The default places no bound: a database without a configured policy
    /// keeps everything it is given. A compiler sets its own policy with
    /// [`QueryDb::set_retained_budget`].
    retained_budget: u64,
}

impl Inner {
    /// Removes the least-recently-used weighted record, skipping `keep`.
    ///
    /// The inserted key is never its own victim: evicting it would throw away
    /// the value the caller just asked for and immediately recompute it. A
    /// record with weight zero is never a victim, because the caller declared
    /// no size for it.
    fn evict_lru(&mut self, keep: Option<&QueryKey>) -> Option<QueryKey> {
        let mut victim: Option<(u64, QueryKey)> = None;
        for (key, record) in &self.queries {
            if record.retained == 0 || keep == Some(key) {
                continue;
            }
            if victim
                .as_ref()
                .is_none_or(|(last_used, _)| record.last_used < *last_used)
            {
                victim = Some((record.last_used, key.clone()));
            }
        }
        let (_, key) = victim?;
        let record = self.queries.remove(&key)?;
        self.resident = self.resident.saturating_sub(record.retained);
        self.stats.evicted = self.stats.evicted.saturating_add(1);
        Some(key)
    }

    /// Evicts until the resident weighted bytes fit the budget.
    ///
    /// An empty victim set stops the loop: the only record left can be the key
    /// being inserted or a record larger than the whole budget, and evicting it
    /// would either discard the current request or leave nothing to evict next
    /// time.
    fn fit_retained(&mut self, keep: Option<&QueryKey>) {
        while self.resident > self.retained_budget {
            if self.evict_lru(keep).is_none() {
                return;
            }
        }
    }
}

/// Counters for one query kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KindStats {
    /// Requests served from the memo table.
    pub hits: u64,
    /// Requests that ran the computation.
    pub misses: u64,
    /// Recomputed queries whose fingerprint did not change.
    pub backdated: u64,
}

/// A snapshot of query activity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryStats {
    /// Requests served from the memo table.
    pub hits: u64,
    /// Requests that ran the computation.
    pub misses: u64,
    /// Recomputed queries whose fingerprint did not change.
    pub backdated: u64,
    /// Inputs whose bytes changed.
    pub input_changes: u64,
    /// Weighted records removed to keep the retained table within its budget.
    pub evicted: u64,
    /// Per-kind counters.
    pub by_kind: BTreeMap<QueryKind, KindStats>,
}

impl QueryStats {
    /// Returns the total number of query requests.
    pub fn total(&self) -> u64 {
        self.hits.saturating_add(self.misses)
    }

    /// Returns the counters that changed since `baseline`.
    ///
    /// A consumer that reports the activity of one program in a session that
    /// compiled others takes a snapshot before the program starts and reports
    /// the difference. Every counter only grows, so the subtraction saturates
    /// instead of wrapping; a kind that did not move is left out, which keeps
    /// the delta empty when nothing happened.
    pub fn since(&self, baseline: &Self) -> Self {
        let mut delta = Self {
            hits: self.hits.saturating_sub(baseline.hits),
            misses: self.misses.saturating_sub(baseline.misses),
            backdated: self.backdated.saturating_sub(baseline.backdated),
            input_changes: self.input_changes.saturating_sub(baseline.input_changes),
            evicted: self.evicted.saturating_sub(baseline.evicted),
            by_kind: BTreeMap::new(),
        };
        for (kind, after) in &self.by_kind {
            let before = baseline.by_kind.get(kind).cloned().unwrap_or_default();
            let kind_delta = KindStats {
                hits: after.hits.saturating_sub(before.hits),
                misses: after.misses.saturating_sub(before.misses),
                backdated: after.backdated.saturating_sub(before.backdated),
            };
            if kind_delta != KindStats::default() {
                delta.by_kind.insert(*kind, kind_delta);
            }
        }
        delta
    }
}

/// A memoizing query database.
///
/// Cloning a `QueryDb` shares the same database. The database is safe to use
/// from multiple threads; a value must be `Send + Sync` to be stored.
#[derive(Clone, Default)]
pub struct QueryDb {
    inner: Arc<Mutex<Inner>>,
}

impl QueryDb {
    /// Creates an empty database.
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs or updates an input.
    ///
    /// The input identity is `(kind, name)`. Reinstalling identical bytes keeps
    /// the previous revision. Installing different bytes advances the global
    /// revision exactly once and invalidates every query whose recorded
    /// dependency points at the old bytes.
    pub fn set_input(
        &self,
        kind: InputKind,
        name: impl Into<String>,
        bytes: impl AsRef<[u8]>,
    ) -> Result<InputId, QueryError> {
        let name = name.into();
        if name.is_empty() {
            return Err(QueryError::EmptyInputName);
        }
        let bytes = bytes.as_ref();
        let digest = digest_bytes(bytes);
        let mut inner = self.lock();
        let identity = (kind, name.clone());
        if let Some(&id) = inner.input_ids.get(&identity) {
            if inner.inputs[id.index()].stamp.digest() != digest {
                inner.revision = next_revision(inner.revision);
                let revision = inner.revision;
                let record = &mut inner.inputs[id.index()];
                record.stamp = InputStamp::new(id, kind, name, revision, digest);
                record.bytes = Arc::from(bytes);
                inner.stats.input_changes = inner.stats.input_changes.saturating_add(1);
            }
            return Ok(id);
        }
        let raw = u32::try_from(inner.inputs.len()).map_err(|_| QueryError::TooManyInputs)?;
        let id = InputId::from_raw(raw);
        inner.revision = next_revision(inner.revision);
        let stamp = InputStamp::new(id, kind, name.clone(), inner.revision, digest);
        inner.inputs.push(InputRecord {
            stamp,
            bytes: Arc::from(bytes),
        });
        inner.input_ids.insert(identity, id);
        inner.stats.input_changes = inner.stats.input_changes.saturating_add(1);
        Ok(id)
    }

    /// Returns the current snapshot for `input`.
    pub fn input(&self, input: InputId) -> Result<InputStamp, QueryError> {
        self.lock()
            .inputs
            .get(input.index())
            .map(|record| record.stamp.clone())
            .ok_or(QueryError::UnknownInput(input))
    }

    /// Returns the current bytes for `input`.
    pub fn input_bytes(&self, input: InputId) -> Result<Arc<[u8]>, QueryError> {
        self.lock()
            .inputs
            .get(input.index())
            .map(|record| Arc::clone(&record.bytes))
            .ok_or(QueryError::UnknownInput(input))
    }

    /// Returns a dependency stamp for the current state of `input`.
    pub fn input_dependency(&self, input: InputId) -> Result<Dependency, QueryError> {
        Ok(Dependency::Input(self.input(input)?))
    }

    /// Returns a dependency stamp for the current result of `key`.
    pub fn query_dependency(&self, key: &QueryKey) -> Result<Dependency, QueryError> {
        let inner = self.lock();
        inner
            .queries
            .get(key)
            .map(|record| Dependency::Query(QueryStamp::new(key.clone(), record.fingerprint)))
            .ok_or_else(|| QueryError::MissingDependency(key.clone()))
    }

    /// Returns the current global revision.
    pub fn revision(&self) -> Revision {
        self.lock().revision
    }

    /// Returns the number of memoized queries.
    pub fn len(&self) -> usize {
        self.lock().queries.len()
    }

    /// Returns whether no derived query is memoized.
    pub fn is_empty(&self) -> bool {
        self.lock().queries.is_empty()
    }

    /// Returns the bytes the resident weighted records retain.
    ///
    /// Only records inserted through [`QueryDb::query_with_retained`] with a
    /// non-zero weight contribute: an unweighted record is not part of the
    /// retained-memory policy.
    pub fn resident_bytes(&self) -> u64 {
        self.lock().resident
    }

    /// Returns the number of registered inputs.
    pub fn input_count(&self) -> usize {
        self.lock().inputs.len()
    }

    /// Returns the total bytes stored by registered inputs.
    ///
    /// Source text and other named byte inputs live here until the database is
    /// dropped; a session reports this alongside resident query bytes so its
    /// memory estimate covers both sides of the query layer.
    pub fn input_payload_bytes(&self) -> u64 {
        self.lock()
            .inputs
            .iter()
            .map(|record| record.bytes.len() as u64)
            .sum()
    }

    /// Sets the bytes of weighted records the table may retain.
    ///
    /// Lowering the budget evicts the least-recently-used weighted records until
    /// the resident bytes fit, so the reported size never depends on when the
    /// policy was configured. Every removal counts as an eviction.
    pub fn set_retained_budget(&self, bytes: u64) {
        let mut inner = self.lock();
        inner.retained_budget = bytes;
        inner.fit_retained(None);
    }

    /// Evicts the least-recently-used weighted record and returns its key.
    ///
    /// Returns `None` when no weighted record is resident. This is the same
    /// choice pressure makes, exposed so a test can prove that eviction leaves
    /// nothing observable behind.
    pub fn evict_one(&self) -> Option<QueryKey> {
        self.lock().evict_lru(None)
    }

    /// Removes every memoized query.
    ///
    /// Inputs and their revisions are retained. Removing a query invalidates
    /// dependents that recorded it, because a missing dependency cannot be
    /// validated. The retained bytes start from zero, since no weighted record
    /// is resident afterwards.
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.queries.clear();
        inner.resident = 0;
    }

    /// Returns a snapshot of the query counters.
    pub fn stats(&self) -> QueryStats {
        self.lock().stats.clone()
    }

    /// Resets the query counters without touching inputs or memoized values.
    pub fn reset_stats(&self) {
        self.lock().stats = QueryStats::default();
    }

    /// Returns a memoized value or computes it.
    ///
    /// `dependencies` must contain every input and derived query the
    /// computation reads. `compute` runs without the database lock. A result
    /// with the same fingerprint as the previous one is backdated: dependents
    /// remain valid. The closure may call [`QueryDb::query`] for other keys;
    /// a recursive path returns [`QueryError::Cycle`].
    ///
    /// The value is unweighted: it never counts against the retained budget and
    /// is therefore never evicted by memory pressure.
    pub fn query<V, F>(
        &self,
        key: QueryKey,
        dependencies: impl IntoIterator<Item = Dependency>,
        compute: F,
    ) -> Result<QueryOutcome<V>, QueryError>
    where
        V: Any + Send + Sync,
        F: FnOnce() -> Result<QueryOutput<V>, QueryError>,
    {
        self.query_with_retained(key, dependencies, |_| 0, compute)
    }

    /// Returns a memoized value, computes it, or evicts to make it fit.
    ///
    /// `retained` declares the bytes the computed value keeps alive while it is
    /// resident. The closure runs only when the value is computed: a hit keeps
    /// the weight recorded by the run that inserted it, and refreshes its
    /// recency.
    ///
    /// When the resident weighted bytes exceed the budget set by
    /// [`QueryDb::set_retained_budget`], the least-recently-used weighted record
    /// is removed, never the key being inserted. Eviction is unobservable
    /// through the value: the computation is pure, so a later request recomputes
    /// the same result, and its fingerprint backdates the dependents exactly as
    /// a revalidation would.
    pub fn query_with_retained<V, W, F>(
        &self,
        key: QueryKey,
        dependencies: impl IntoIterator<Item = Dependency>,
        retained: W,
        compute: F,
    ) -> Result<QueryOutcome<V>, QueryError>
    where
        V: Any + Send + Sync,
        W: FnOnce(&V) -> u64,
        F: FnOnce() -> Result<QueryOutput<V>, QueryError>,
    {
        let _active = ActiveGuard::enter(&key)?;
        let dependencies: Vec<Dependency> = dependencies.into_iter().collect();

        {
            let mut inner = self.lock();
            let hit = match inner.queries.get(&key) {
                Some(record) if !record.value.is::<V>() => {
                    return Err(QueryError::TypeMismatch { key });
                }
                Some(record) => {
                    record.dependencies == dependencies && valid(&inner, &record.dependencies)
                }
                None => false,
            };
            if hit {
                inner.clock = inner.clock.saturating_add(1);
                let clock = inner.clock;
                let record = inner
                    .queries
                    .get_mut(&key)
                    .expect("the hit record is resident under this lock");
                record.last_used = clock;
                let value = Arc::clone(&record.value);
                let fingerprint = record.fingerprint;
                record_stats(&mut inner.stats, key.kind(), true, false);
                drop(inner);
                let value = value
                    .downcast::<V>()
                    .map_err(|_| QueryError::TypeMismatch { key })?;
                return Ok(QueryOutcome::new(value, fingerprint, false, false));
            }
        }

        let output = compute()?;
        let (value, fingerprint) = output.into_parts();
        if fingerprint == Fingerprint::ZERO {
            return Err(QueryError::InvalidFingerprint { key });
        }
        let weight = retained(&value);
        let value: Arc<dyn Any + Send + Sync> = Arc::new(value);

        let mut inner = self.lock();
        let previous = match inner.queries.get(&key) {
            Some(previous) if !previous.value.is::<V>() => {
                return Err(QueryError::TypeMismatch { key });
            }
            Some(previous) => Some((previous.fingerprint, previous.changed_at, previous.retained)),
            None => None,
        };
        let (backdated, changed_at) = match previous {
            Some((before, changed_at, _)) => (
                before == fingerprint,
                if before == fingerprint {
                    changed_at
                } else {
                    inner.revision
                },
            ),
            None => (false, inner.revision),
        };
        if let Some((_, _, replaced)) = previous {
            inner.resident = inner.resident.saturating_sub(replaced);
        }
        inner.resident = inner.resident.saturating_add(weight);
        inner.clock = inner.clock.saturating_add(1);
        let last_used = inner.clock;
        inner.queries.insert(
            key.clone(),
            QueryRecord {
                value: Arc::clone(&value),
                fingerprint,
                dependencies,
                changed_at,
                retained: weight,
                last_used,
            },
        );
        record_stats(&mut inner.stats, key.kind(), false, backdated);
        inner.fit_retained(Some(&key));
        drop(inner);
        let value = value
            .downcast::<V>()
            .map_err(|_| QueryError::TypeMismatch { key })?;
        Ok(QueryOutcome::new(value, fingerprint, true, backdated))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl fmt::Debug for QueryDb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.lock();
        f.debug_struct("QueryDb")
            .field("inputs", &inner.inputs.len())
            .field("queries", &inner.queries.len())
            .field("revision", &inner.revision)
            .finish_non_exhaustive()
    }
}

fn valid(inner: &Inner, dependencies: &[Dependency]) -> bool {
    dependencies.iter().all(|dependency| match dependency {
        Dependency::Input(stamp) => inner
            .inputs
            .get(stamp.id().index())
            .is_some_and(|record| record.stamp.digest() == stamp.digest()),
        Dependency::Query(stamp) => inner
            .queries
            .get(stamp.key())
            .is_some_and(|record| record.fingerprint == stamp.fingerprint()),
    })
}

fn record_stats(stats: &mut QueryStats, kind: QueryKind, hit: bool, backdated: bool) {
    let kind = stats.by_kind.entry(kind).or_default();
    if hit {
        stats.hits = stats.hits.saturating_add(1);
        kind.hits = kind.hits.saturating_add(1);
    } else {
        stats.misses = stats.misses.saturating_add(1);
        kind.misses = kind.misses.saturating_add(1);
    }
    if backdated {
        stats.backdated = stats.backdated.saturating_add(1);
        kind.backdated = kind.backdated.saturating_add(1);
    }
}

fn next_revision(revision: Revision) -> Revision {
    Revision::from_raw(revision.as_raw().saturating_add(1))
}

fn digest_bytes(bytes: &[u8]) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_bytes(bytes);
    hasher.finish()
}

struct ActiveGuard {
    key: QueryKey,
}

impl ActiveGuard {
    fn enter(key: &QueryKey) -> Result<Self, QueryError> {
        ACTIVE.with(|active| {
            let mut stack = active.borrow_mut();
            if stack.iter().any(|active| active == key) {
                let mut path = stack.clone();
                path.push(key.clone());
                return Err(QueryError::Cycle { path });
            }
            stack.push(key.clone());
            Ok(Self { key: key.clone() })
        })
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE.with(|active| {
            let mut stack = active.borrow_mut();
            if let Some(position) = stack.iter().rposition(|key| key == &self.key) {
                stack.remove(position);
            }
        });
    }
}
