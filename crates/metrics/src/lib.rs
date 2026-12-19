//! Bounded process metrics for the editor stack.
//!
//! Stage timers and counters use fixed-size atomics, so recording costs one
//! relaxed load and a small update and needs no lock or allocation. Snapshots
//! expose the same fixed set of names to `seal/status` and the benchmark
//! harness. Detailed per-request traces are opt-in through [`trace`]; when
//! tracing is disabled no thread-local or global trace storage is touched.

#![warn(missing_docs)]

mod trace;

pub use trace::{
    TraceRecord, TraceSample, TraceScope, drain_traces, record_duration, set_trace_enabled,
    trace_enabled,
};

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One timed stage of server, host, query, or compiler work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Stage {
    /// Document synchronization on the server loop.
    Sync,
    /// Snapshot acquisition and view materialization.
    Snapshot,
    /// Parsing one source file.
    Parse,
    /// Header lowering and header facts.
    Header,
    /// Body lowering and type checking.
    Body,
    /// Compiler lowering inside `seal-hir`.
    Lowering,
    /// Worker feature execution.
    Feature,
    /// LSP value conversion and response construction.
    Conversion,
    /// JSON serialization of an outgoing frame.
    Serialization,
    /// Time a task waits in the scheduler queue.
    QueueWait,
    /// Time spent waiting for a lock.
    LockWait,
    /// External checker execution.
    Checker,
    /// Time from a cancellation request to its observation.
    CancelObservation,
}

/// The number of tracked stages.
pub const STAGE_COUNT: usize = 13;

/// Every stage in fixed index order.
pub const ALL_STAGES: [Stage; STAGE_COUNT] = [
    Stage::Sync,
    Stage::Snapshot,
    Stage::Parse,
    Stage::Header,
    Stage::Body,
    Stage::Lowering,
    Stage::Feature,
    Stage::Conversion,
    Stage::Serialization,
    Stage::QueueWait,
    Stage::LockWait,
    Stage::Checker,
    Stage::CancelObservation,
];

/// Returns the stable name of one stage.
pub const fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Sync => "sync",
        Stage::Snapshot => "snapshot",
        Stage::Parse => "parse",
        Stage::Header => "header",
        Stage::Body => "body",
        Stage::Lowering => "lowering",
        Stage::Feature => "feature",
        Stage::Conversion => "conversion",
        Stage::Serialization => "serialization",
        Stage::QueueWait => "queueWait",
        Stage::LockWait => "lockWait",
        Stage::Checker => "checker",
        Stage::CancelObservation => "cancelObservation",
    }
}

/// One fixed counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Counter {
    /// A cache answered a lookup.
    CacheHits,
    /// A cache lookup missed.
    CacheMisses,
    /// A cache build was started while another for the same key ran.
    DuplicateBuilds,
    /// A result was rejected because its state was stale.
    StaleResults,
    /// A result was dropped before it could be sent.
    DroppedResults,
    /// A task was rejected because its queue was full.
    BusyResponses,
    /// A request was cancelled by the client.
    CancelledRequests,
    /// A document synchronization failure occurred.
    SyncFailures,
    /// A diagnostics publication was sent.
    DiagnosticsPublished,
    /// A checker run was started.
    CheckerRuns,
    /// A notification was dropped because its queue was full or closed.
    DroppedNotifications,
    /// A replaceable notification was replaced by a newer one.
    CoalescedNotifications,
    /// A transport actor failed or forced the connection to close.
    TransportFailures,
    /// A prepared response or notification was serialized.
    PreparedMessages,
    /// Serialized payload bytes produced on the prepared path.
    SerializationBytes,
    /// A hover payload was shortened or its actions were omitted.
    HoverTruncations,
    /// A completion payload was shortened or stopped at a cap.
    CompletionTruncations,
    /// A signature-help payload was shortened or stopped at a cap.
    SignatureTruncations,
    /// A code-action payload was shortened or stopped at a cap.
    CodeActionTruncations,
    /// A diagnostic payload was shortened, capped, or had fields omitted.
    DiagnosticTruncations,
    /// Semantic tokens exceeded the token or wire-byte cap.
    SemanticTokenCaps,
    /// An inlay-hint payload was shortened or stopped at a cap.
    InlayHintTruncations,
    /// A document-symbol payload was shortened or stopped at a cap.
    DocumentSymbolTruncations,
    /// A folding-range payload was shortened or stopped at a cap.
    FoldingTruncations,
    /// A selection-range payload was shortened or stopped at a cap.
    SelectionTruncations,
    /// An expansion-lens payload was shortened or stopped at a cap.
    ExpansionLensTruncations,
    /// A conversion or serialization failed and produced a protocol error.
    PreparationFailures,
    /// A soft or hard feature deadline expired and was observed.
    DeadlineExpirations,
    /// A request answered `SERVER_CANCELLED` because its deadline expired.
    ServerCancelled,
}

/// The number of tracked counters.
pub const COUNTER_COUNT: usize = 29;

/// Every counter in fixed index order.
pub const ALL_COUNTERS: [Counter; COUNTER_COUNT] = [
    Counter::CacheHits,
    Counter::CacheMisses,
    Counter::DuplicateBuilds,
    Counter::StaleResults,
    Counter::DroppedResults,
    Counter::BusyResponses,
    Counter::CancelledRequests,
    Counter::SyncFailures,
    Counter::DiagnosticsPublished,
    Counter::CheckerRuns,
    Counter::DroppedNotifications,
    Counter::CoalescedNotifications,
    Counter::TransportFailures,
    Counter::PreparedMessages,
    Counter::SerializationBytes,
    Counter::HoverTruncations,
    Counter::CompletionTruncations,
    Counter::SignatureTruncations,
    Counter::CodeActionTruncations,
    Counter::DiagnosticTruncations,
    Counter::SemanticTokenCaps,
    Counter::InlayHintTruncations,
    Counter::DocumentSymbolTruncations,
    Counter::FoldingTruncations,
    Counter::SelectionTruncations,
    Counter::ExpansionLensTruncations,
    Counter::PreparationFailures,
    Counter::DeadlineExpirations,
    Counter::ServerCancelled,
];

/// Returns the stable name of one counter.
pub const fn counter_name(counter: Counter) -> &'static str {
    match counter {
        Counter::CacheHits => "cacheHits",
        Counter::CacheMisses => "cacheMisses",
        Counter::DuplicateBuilds => "duplicateBuilds",
        Counter::StaleResults => "staleResults",
        Counter::DroppedResults => "droppedResults",
        Counter::BusyResponses => "busyResponses",
        Counter::CancelledRequests => "cancelledRequests",
        Counter::SyncFailures => "syncFailures",
        Counter::DiagnosticsPublished => "diagnosticsPublished",
        Counter::CheckerRuns => "checkerRuns",
        Counter::DroppedNotifications => "droppedNotifications",
        Counter::CoalescedNotifications => "coalescedNotifications",
        Counter::TransportFailures => "transportFailures",
        Counter::PreparedMessages => "preparedMessages",
        Counter::SerializationBytes => "serializationBytes",
        Counter::HoverTruncations => "hoverTruncations",
        Counter::CompletionTruncations => "completionTruncations",
        Counter::SignatureTruncations => "signatureTruncations",
        Counter::CodeActionTruncations => "codeActionTruncations",
        Counter::DiagnosticTruncations => "diagnosticTruncations",
        Counter::SemanticTokenCaps => "semanticTokenCaps",
        Counter::InlayHintTruncations => "inlayHintTruncations",
        Counter::DocumentSymbolTruncations => "documentSymbolTruncations",
        Counter::FoldingTruncations => "foldingTruncations",
        Counter::SelectionTruncations => "selectionTruncations",
        Counter::ExpansionLensTruncations => "expansionLensTruncations",
        Counter::PreparationFailures => "preparationFailures",
        Counter::DeadlineExpirations => "deadlineExpirations",
        Counter::ServerCancelled => "serverCancelled",
    }
}

/// One live gauge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Gauge {
    /// Tasks queued on the latency lane.
    QueueLatency,
    /// Tasks queued on the normal lane.
    QueueNormal,
    /// Tasks queued on the background lane.
    QueueBackground,
    /// Documents with pending diagnostics.
    PendingDiagnostics,
    /// Files with published diagnostics.
    PublishedFiles,
    /// Tasks currently executing on workers.
    ActiveTasks,
    /// Client messages currently queued for the dispatcher.
    QueueIngressMessages,
    /// Accounted client bytes currently queued for the dispatcher.
    QueueIngressBytes,
    /// Outgoing messages currently queued for the writer.
    QueueOutgoingMessages,
    /// Accounted outgoing bytes currently queued for the writer.
    QueueOutgoingBytes,
}

/// The number of tracked gauges.
pub const GAUGE_COUNT: usize = 10;

/// Every gauge in fixed index order.
pub const ALL_GAUGES: [Gauge; GAUGE_COUNT] = [
    Gauge::QueueLatency,
    Gauge::QueueNormal,
    Gauge::QueueBackground,
    Gauge::PendingDiagnostics,
    Gauge::PublishedFiles,
    Gauge::ActiveTasks,
    Gauge::QueueIngressMessages,
    Gauge::QueueIngressBytes,
    Gauge::QueueOutgoingMessages,
    Gauge::QueueOutgoingBytes,
];

/// Returns the stable name of one gauge.
pub const fn gauge_name(gauge: Gauge) -> &'static str {
    match gauge {
        Gauge::QueueLatency => "queueLatency",
        Gauge::QueueNormal => "queueNormal",
        Gauge::QueueBackground => "queueBackground",
        Gauge::PendingDiagnostics => "pendingDiagnostics",
        Gauge::PublishedFiles => "publishedFiles",
        Gauge::ActiveTasks => "activeTasks",
        Gauge::QueueIngressMessages => "queueIngressMessages",
        Gauge::QueueIngressBytes => "queueIngressBytes",
        Gauge::QueueOutgoingMessages => "queueOutgoingMessages",
        Gauge::QueueOutgoingBytes => "queueOutgoingBytes",
    }
}

/// The accumulated sample of one stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageStat {
    /// Number of completed samples.
    pub count: u64,
    /// Total duration in nanoseconds.
    pub total_ns: u64,
    /// Longest sample in nanoseconds.
    pub max_ns: u64,
}

impl StageStat {
    /// Returns the mean duration in nanoseconds, or zero with no samples.
    pub fn mean_ns(&self) -> u64 {
        self.total_ns.checked_div(self.count).unwrap_or(0)
    }
}

/// A stage answered by a latency histogram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Histogram {
    /// Time a task waits in the scheduler queue.
    QueueWait,
    /// Time spent waiting for a lock.
    LockWait,
    /// Time from a cancellation request to its observation.
    CancelObservation,
}

/// The number of tracked histograms.
pub const HISTOGRAM_COUNT: usize = 3;

/// Number of latency buckets in each tracked histogram.
pub const HISTOGRAM_BUCKETS: usize = 12;

/// Upper bounds of the histogram buckets, in nanoseconds.
///
/// The final bucket has no upper bound and catches every larger sample.
pub const HISTOGRAM_BOUNDS_NS: [u64; HISTOGRAM_BUCKETS - 1] = [
    100_000,
    500_000,
    1_000_000,
    5_000_000,
    10_000_000,
    50_000_000,
    100_000_000,
    500_000_000,
    1_000_000_000,
    5_000_000_000,
    10_000_000_000,
];

/// Every histogram in fixed index order.
pub const ALL_HISTOGRAMS: [Histogram; HISTOGRAM_COUNT] = [
    Histogram::QueueWait,
    Histogram::LockWait,
    Histogram::CancelObservation,
];

/// Returns the stable name of one histogram.
pub const fn histogram_name(histogram: Histogram) -> &'static str {
    match histogram {
        Histogram::QueueWait => "queueWait",
        Histogram::LockWait => "lockWait",
        Histogram::CancelObservation => "cancelObservation",
    }
}

/// Returns the histogram that aggregates `stage`, when it has one.
pub const fn histogram_for_stage(stage: Stage) -> Option<Histogram> {
    match stage {
        Stage::QueueWait => Some(Histogram::QueueWait),
        Stage::LockWait => Some(Histogram::LockWait),
        Stage::CancelObservation => Some(Histogram::CancelObservation),
        _ => None,
    }
}

/// The accumulated fixed-bucket sample of one histogram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistogramStat {
    /// Number of recorded samples.
    pub count: u64,
    /// Sample count per bucket; the last bucket has no upper bound.
    pub buckets: [u64; HISTOGRAM_BUCKETS],
    /// Longest recorded sample in nanoseconds.
    pub max_ns: u64,
}

impl HistogramStat {
    /// Returns the sample count in `bucket`.
    pub fn bucket(&self, bucket: usize) -> u64 {
        self.buckets.get(bucket).copied().unwrap_or(0)
    }

    /// Returns the upper-bound estimate of the 95th percentile in nanoseconds.
    ///
    /// The last bucket has no upper bound, so its estimate uses the longest
    /// recorded sample instead of the bucket boundary.
    pub fn p95_ns(&self) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let target = self.count.saturating_mul(95).div_ceil(100);
        let mut cumulative = 0u64;
        for (index, bucket) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(*bucket);
            if cumulative >= target {
                return HISTOGRAM_BOUNDS_NS
                    .get(index)
                    .copied()
                    .unwrap_or(self.max_ns);
            }
        }
        self.max_ns
    }
}

/// A point-in-time copy of every metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetricsSnapshot {
    /// Per-stage timings.
    pub stages: [StageStat; STAGE_COUNT],
    /// Counter values.
    pub counters: [u64; COUNTER_COUNT],
    /// Gauge values.
    pub gauges: [u64; GAUGE_COUNT],
    /// Fixed-bucket latency histograms.
    pub histograms: [HistogramStat; HISTOGRAM_COUNT],
}

impl MetricsSnapshot {
    /// Returns the counter value of `counter`.
    pub fn counter(&self, counter: Counter) -> u64 {
        self.counters[counter as usize]
    }

    /// Returns the gauge value of `gauge`.
    pub fn gauge(&self, gauge: Gauge) -> u64 {
        self.gauges[gauge as usize]
    }

    /// Returns the stage statistic of `stage`.
    pub fn stage(&self, stage: Stage) -> StageStat {
        self.stages[stage as usize]
    }

    /// Returns the histogram of `histogram`.
    pub fn histogram(&self, histogram: Histogram) -> HistogramStat {
        self.histograms[histogram as usize]
    }

    /// Returns only what changed since `before`, keeping current gauges.
    pub fn delta_since(&self, before: &Self) -> Self {
        let mut stages = [StageStat::default(); STAGE_COUNT];
        for (index, stat) in stages.iter_mut().enumerate() {
            let now = self.stages[index];
            let old = before.stages[index];
            let count = now.count.saturating_sub(old.count);
            *stat = StageStat {
                count,
                total_ns: now.total_ns.saturating_sub(old.total_ns),
                max_ns: if count == 0 { 0 } else { now.max_ns },
            };
        }
        let mut counters = [0u64; COUNTER_COUNT];
        for (index, counter) in counters.iter_mut().enumerate() {
            *counter = self.counters[index].saturating_sub(before.counters[index]);
        }
        let mut histograms = [HistogramStat::default(); HISTOGRAM_COUNT];
        for (index, histogram) in histograms.iter_mut().enumerate() {
            let now = self.histograms[index];
            let old = before.histograms[index];
            let mut stat = HistogramStat {
                count: now.count.saturating_sub(old.count),
                buckets: [0; HISTOGRAM_BUCKETS],
                max_ns: if now.count == old.count {
                    0
                } else {
                    now.max_ns
                },
            };
            for (bucket, value) in stat.buckets.iter_mut().enumerate() {
                *value = now.buckets[bucket].saturating_sub(old.buckets[bucket]);
            }
            *histogram = stat;
        }
        Self {
            stages,
            counters,
            gauges: self.gauges,
            histograms,
        }
    }
}

struct StageSlot {
    count: AtomicU64,
    total_ns: AtomicU64,
    max_ns: AtomicU64,
}

impl StageSlot {
    const fn new() -> Self {
        Self {
            count: AtomicU64::new(0),
            total_ns: AtomicU64::new(0),
            max_ns: AtomicU64::new(0),
        }
    }
}

struct HistogramSlot {
    count: AtomicU64,
    buckets: [AtomicU64; HISTOGRAM_BUCKETS],
    max_ns: AtomicU64,
}

impl HistogramSlot {
    const fn new() -> Self {
        Self {
            count: AtomicU64::new(0),
            buckets: [const { AtomicU64::new(0) }; HISTOGRAM_BUCKETS],
            max_ns: AtomicU64::new(0),
        }
    }

    fn record(&self, ns: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.max_ns.fetch_max(ns, Ordering::Relaxed);
        let bucket = HISTOGRAM_BOUNDS_NS
            .iter()
            .position(|bound| ns <= *bound)
            .unwrap_or(HISTOGRAM_BUCKETS - 1);
        self.buckets[bucket].fetch_add(1, Ordering::Relaxed);
    }
}

struct Metrics {
    stages: [StageSlot; STAGE_COUNT],
    counters: [AtomicU64; COUNTER_COUNT],
    gauges: [AtomicU64; GAUGE_COUNT],
    histograms: [HistogramSlot; HISTOGRAM_COUNT],
}

impl Metrics {
    const fn new() -> Self {
        Self {
            stages: [const { StageSlot::new() }; STAGE_COUNT],
            counters: [const { AtomicU64::new(0) }; COUNTER_COUNT],
            gauges: [const { AtomicU64::new(0) }; GAUGE_COUNT],
            histograms: [const { HistogramSlot::new() }; HISTOGRAM_COUNT],
        }
    }
}

static METRICS: Metrics = Metrics::new();

/// Converts a duration to nanoseconds without overflowing `u64`.
fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// Records one completed stage sample.
pub fn record_stage(stage: Stage, duration: Duration) {
    let ns = nanos(duration);
    let slot = &METRICS.stages[stage as usize];
    slot.count.fetch_add(1, Ordering::Relaxed);
    slot.total_ns.fetch_add(ns, Ordering::Relaxed);
    slot.max_ns.fetch_max(ns, Ordering::Relaxed);
    if let Some(histogram) = histogram_for_stage(stage) {
        METRICS.histograms[histogram as usize].record(ns);
    }
    trace::record(stage, ns);
}

/// A scoped stage timer; dropping it records the elapsed duration.
pub struct Timer {
    stage: Stage,
    started: Instant,
}

impl Timer {
    /// Starts timing `stage`.
    pub fn start(stage: Stage) -> Self {
        Self {
            stage,
            started: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        record_stage(self.stage, self.started.elapsed());
    }
}

/// Increments `counter` by one.
pub fn increment(counter: Counter) {
    add(counter, 1);
}

/// Adds `amount` to `counter`.
pub fn add(counter: Counter, amount: u64) {
    METRICS.counters[counter as usize].fetch_add(amount, Ordering::Relaxed);
}

/// Sets `gauge` to `value`.
pub fn set_gauge(gauge: Gauge, value: u64) {
    METRICS.gauges[gauge as usize].store(value, Ordering::Relaxed);
}

/// Adds `delta` to `gauge` and returns the previous value.
pub fn add_gauge(gauge: Gauge, delta: i64) -> u64 {
    let slot = &METRICS.gauges[gauge as usize];
    if delta >= 0 {
        slot.fetch_add(delta as u64, Ordering::Relaxed)
    } else {
        slot.fetch_sub(delta.unsigned_abs(), Ordering::Relaxed)
    }
}

/// Records one cancellation observation latency.
pub fn record_cancel_observation(duration: Duration) {
    record_stage(Stage::CancelObservation, duration);
}

/// Captures a snapshot of every metric.
pub fn snapshot() -> MetricsSnapshot {
    let mut stages = [StageStat::default(); STAGE_COUNT];
    for (index, stat) in stages.iter_mut().enumerate() {
        let slot = &METRICS.stages[index];
        *stat = StageStat {
            count: slot.count.load(Ordering::Relaxed),
            total_ns: slot.total_ns.load(Ordering::Relaxed),
            max_ns: slot.max_ns.load(Ordering::Relaxed),
        };
    }
    let mut counters = [0u64; COUNTER_COUNT];
    for (index, counter) in counters.iter_mut().enumerate() {
        *counter = METRICS.counters[index].load(Ordering::Relaxed);
    }
    let mut gauges = [0u64; GAUGE_COUNT];
    for (index, gauge) in gauges.iter_mut().enumerate() {
        *gauge = METRICS.gauges[index].load(Ordering::Relaxed);
    }
    let mut histograms = [HistogramStat::default(); HISTOGRAM_COUNT];
    for (index, stat) in histograms.iter_mut().enumerate() {
        let slot = &METRICS.histograms[index];
        stat.count = slot.count.load(Ordering::Relaxed);
        stat.max_ns = slot.max_ns.load(Ordering::Relaxed);
        for (bucket, value) in stat.buckets.iter_mut().enumerate() {
            *value = slot.buckets[bucket].load(Ordering::Relaxed);
        }
    }
    MetricsSnapshot {
        stages,
        counters,
        gauges,
        histograms,
    }
}

/// Resets every stage, counter, and gauge; intended for tests and benchmarks.
pub fn reset() {
    for slot in &METRICS.stages {
        slot.count.store(0, Ordering::Relaxed);
        slot.total_ns.store(0, Ordering::Relaxed);
        slot.max_ns.store(0, Ordering::Relaxed);
    }
    for counter in &METRICS.counters {
        counter.store(0, Ordering::Relaxed);
    }
    for gauge in &METRICS.gauges {
        gauge.store(0, Ordering::Relaxed);
    }
    for histogram in &METRICS.histograms {
        histogram.count.store(0, Ordering::Relaxed);
        histogram.max_ns.store(0, Ordering::Relaxed);
        for bucket in &histogram.buckets {
            bucket.store(0, Ordering::Relaxed);
        }
    }
    trace::clear();
}

/// Returns the current process resident set size in KiB, or zero when the
/// platform does not expose it.
pub fn process_rss_kb() -> u64 {
    let Ok(statm) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let mut fields = statm.split_whitespace();
    let _size = fields.next();
    let Some(resident) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
        return 0;
    };
    // Linux reports resident pages here; the process page size is 4 KiB on
    // every supported target, so the conversion needs no unsafe syscall.
    resident.saturating_mul(4)
}

/// Returns the current monotonic clock value in nanoseconds.
pub fn now_ns() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    nanos(start.elapsed())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::{
        Counter, Gauge, HISTOGRAM_BOUNDS_NS, Histogram, MetricsSnapshot, Stage, StageStat, Timer,
        add, counter_name, gauge_name, increment, record_cancel_observation, record_stage, reset,
        set_gauge, snapshot, stage_name,
    };

    static LOCK: Mutex<()> = Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn stage_timings_accumulate_and_take_the_maximum() {
        let _guard = lock();
        reset();
        record_stage(Stage::Parse, Duration::from_micros(2));
        record_stage(Stage::Parse, Duration::from_micros(5));
        {
            let _timer = Timer::start(Stage::Sync);
        }
        let snapshot = snapshot();
        let parse = snapshot.stage(Stage::Parse);
        assert_eq!(parse.count, 2);
        assert_eq!(parse.total_ns, 7_000);
        assert_eq!(parse.max_ns, 5_000);
        assert_eq!(snapshot.stage(Stage::Sync).count, 1);
        assert_eq!(stage_name(Stage::Parse), "parse");
    }

    #[test]
    fn counters_and_gauges_are_bounded_fixed_sets() {
        let _guard = lock();
        reset();
        increment(Counter::CacheHits);
        add(Counter::CacheMisses, 3);
        set_gauge(Gauge::QueueLatency, 7);
        let snapshot = snapshot();
        assert_eq!(snapshot.counter(Counter::CacheHits), 1);
        assert_eq!(snapshot.counter(Counter::CacheMisses), 3);
        assert_eq!(snapshot.gauge(Gauge::QueueLatency), 7);
        assert_eq!(counter_name(Counter::CacheHits), "cacheHits");
        assert_eq!(gauge_name(Gauge::QueueLatency), "queueLatency");
    }

    #[test]
    fn a_delta_reports_only_new_samples_and_keeps_gauges() {
        let _guard = lock();
        reset();
        record_stage(Stage::Parse, Duration::from_micros(1));
        increment(Counter::CacheHits);
        set_gauge(Gauge::QueueLatency, 2);
        let before = snapshot();
        record_stage(Stage::Parse, Duration::from_micros(3));
        increment(Counter::CacheHits);
        set_gauge(Gauge::QueueLatency, 5);
        let now = snapshot();
        let delta = now.delta_since(&before);
        assert_eq!(delta.stage(Stage::Parse).count, 1);
        assert_eq!(delta.stage(Stage::Parse).total_ns, 3_000);
        assert_eq!(delta.counter(Counter::CacheHits), 1);
        assert_eq!(delta.gauge(Gauge::QueueLatency), 5);
        let empty = now.delta_since(&now);
        assert_eq!(empty.stage(Stage::Parse).count, 0);
        assert_eq!(empty.stage(Stage::Parse).max_ns, 0);
        assert_eq!(empty.counter(Counter::CacheHits), 0);
        assert_eq!(empty.gauge(Gauge::QueueLatency), 5);
    }

    #[test]
    fn cancellation_observation_is_a_stage() {
        let _guard = lock();
        reset();
        record_cancel_observation(Duration::from_micros(4));
        let snapshot = snapshot();
        assert_eq!(snapshot.stage(Stage::CancelObservation).count, 1);
        assert_eq!(snapshot.stage(Stage::CancelObservation).max_ns, 4_000);
    }

    #[test]
    fn histograms_record_buckets_p95_max_and_delta() {
        let _guard = lock();
        reset();
        record_stage(Stage::QueueWait, Duration::from_micros(2));
        record_stage(Stage::QueueWait, Duration::from_millis(2));
        record_cancel_observation(Duration::from_millis(300));
        let before = snapshot();
        let queue = before.histogram(Histogram::QueueWait);
        assert_eq!(queue.count, 2);
        assert_eq!(queue.bucket(0), 1, "2 us falls in the first bucket");
        assert_eq!(queue.bucket(3), 1, "2 ms falls in the 5 ms bucket");
        assert_eq!(queue.max_ns, 2_000_000);
        assert_eq!(queue.p95_ns(), HISTOGRAM_BOUNDS_NS[3]);
        let cancel = before.histogram(Histogram::CancelObservation);
        assert_eq!(cancel.count, 1);
        assert_eq!(cancel.max_ns, 300_000_000);
        assert_eq!(cancel.p95_ns(), HISTOGRAM_BOUNDS_NS[7]);

        record_cancel_observation(Duration::from_millis(20));
        let now = snapshot();
        let delta = now.delta_since(&before);
        let cancel_delta = delta.histogram(Histogram::CancelObservation);
        assert_eq!(cancel_delta.count, 1);
        assert_eq!(cancel_delta.buckets.iter().sum::<u64>(), 1);
        assert!(cancel_delta.max_ns >= 20_000_000);
        assert_eq!(cancel_delta.p95_ns(), HISTOGRAM_BOUNDS_NS[5]);
        let empty = now.delta_since(&now);
        assert_eq!(empty.histogram(Histogram::CancelObservation).count, 0);
        assert_eq!(empty.histogram(Histogram::CancelObservation).p95_ns(), 0);
        assert_eq!(empty.histogram(Histogram::QueueWait).count, 0);
    }

    #[test]
    fn an_empty_stage_stat_has_zero_mean() {
        let stat = StageStat::default();
        assert_eq!(stat.mean_ns(), 0);
        let stat = StageStat {
            count: 2,
            total_ns: 10,
            max_ns: 6,
        };
        assert_eq!(stat.mean_ns(), 5);
    }

    #[test]
    fn snapshots_are_independent_copies() {
        let _guard = lock();
        reset();
        let before: MetricsSnapshot = snapshot();
        record_stage(Stage::Parse, Duration::from_micros(1));
        let after = snapshot();
        assert_eq!(after.stage(Stage::Parse).count, 1);
        assert_eq!(before.stage(Stage::Parse).count, 0);
    }
}
