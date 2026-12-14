//! Wall-clock and work accounting for macro expansion.
//!
//! `--timings=macros` answers what a profile cannot: how much of a build went to
//! compiling definitions, how much to running invocations, and how many of those
//! runs the memo answered instead of the interpreter. The numbers are recorded at
//! the two places that own the work — the driver's `DefinitionHost` and
//! [`crate::engine::run`] — and read once, when the build prints its report or
//! writes the `expand.v1` document.
//!
//! The collector is off unless the flag is on. Every entry point checks that
//! first, so a build that did not ask for timings pays one relaxed load per
//! definition and per invocation and nothing else: no clock read, no formatting,
//! no allocation.
//!
//! Nanoseconds measure this process on this machine. They are never part of a
//! cache key, a fingerprint, a diagnostic, or a golden file; the document's
//! `timings` object appears only when the flag asked for it, so a golden written
//! without it stays byte-identical.
//!
//! What is deliberately absent in this phase is the number of allocations the
//! kernel performed. Counting them needs an accounting allocator inside the
//! kernel, which is a change to the kernel's object model and lands with it; the
//! work counters here (steps, tokens, host calls) are the kernel's own and are
//! exact today.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use seal_hir::ExpansionCost;
use serde_json::{Value, json};

/// What one build did with macros, as it was measured.
///
/// A snapshot is a plain value: the collector is behind a shared reference while
/// a build runs, and the report is rendered from the numbers read at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimingSnapshot {
    /// Calls to compile a definition, including the ones that asked for more
    /// bodies and ran again.
    pub definition_attempts: u64,
    /// Definitions that finished compiling.
    pub definitions_compiled: u64,
    /// Nanoseconds spent compiling definitions, every attempt included.
    pub definition_nanos: u64,
    /// Invocations that ran in the interpreter, nested runs included.
    pub runs: u64,
    /// Nanoseconds spent running invocations.
    pub invocation_nanos: u64,
    /// Invocations the memo table answered without running.
    pub hits: u64,
    /// Steps the runs spent, as the records charge them.
    pub steps: u64,
    /// Tokens the runs emitted.
    pub tokens: u64,
    /// Host calls the runs made.
    pub host_calls: u64,
    /// Bytes the outputs of the runs retain.
    pub output_bytes: u64,
    /// Bytes the widest single output retains.
    pub peak_output_bytes: u64,
    /// How many drains the build ran.
    pub drains: u64,
    /// How many batches the pool ran.
    pub pool_batches: u64,
    /// The wall time those batches took.
    ///
    /// A batch is the pooled part of a drain: the runs themselves, spread over
    /// the workers. The drain above is everything the round cost on the live
    /// thread, preparation and application included, so the two lines answer
    /// different questions and a reader wants both.
    pub pool_nanos: u64,
    /// The wall time the drains took, together.
    ///
    /// A drain is the phase that runs a round's invocations, whichever thread
    /// runs them. The runs above add up their own durations, so on one worker
    /// the two numbers agree; on several the drain is what a user waits for and
    /// the sum is the work they share.
    pub drain_nanos: u64,
}

impl TimingSnapshot {
    /// Renders the document's `timings` object.
    ///
    /// The shape mirrors the report: what compilation cost, what running cost,
    /// what the runs spent, and how much output they left behind.
    pub fn json(&self) -> Value {
        json!({
            "definitions": {
                "attempts": self.definition_attempts,
                "compiled": self.definitions_compiled,
                "nanos": self.definition_nanos,
            },
            "invocations": {
                "runs": self.runs,
                "hits": self.hits,
                "nanos": self.invocation_nanos,
            },
            "cost": {
                "steps": self.steps,
                "tokens": self.tokens,
                "host_calls": self.host_calls,
            },
            "output": {
                "retained_bytes": self.output_bytes,
                "peak_bytes": self.peak_output_bytes,
            },
            "drains": {
                "count": self.drains,
                "nanos": self.drain_nanos,
            },
            "pool": {
                "batches": self.pool_batches,
                "nanos": self.pool_nanos,
            },
        })
    }

    /// Renders the report `--timings=macros` prints.
    ///
    /// One line per question, in the order a reader asks them: what compiling
    /// definitions cost, what running them cost, what the runs spent, and how
    /// much of it survives as output.
    pub fn report(&self) -> String {
        let mut output = String::new();
        // The cost and output lines have no time of their own; their time cell
        // stays empty so the numbers line up with the work column above.
        let blank = "";
        let _ = writeln!(output, "{:<22} {:>12}  work", "macro phase", "time");
        let _ = writeln!(
            output,
            "{:<22} {:>9.3} ms  attempts {}, compiled {}",
            "compile-definitions",
            millis(self.definition_nanos),
            self.definition_attempts,
            self.definitions_compiled
        );
        let _ = writeln!(
            output,
            "{:<22} {:>9.3} ms  runs {}, hits {}",
            "run-invocations",
            millis(self.invocation_nanos),
            self.runs,
            self.hits
        );
        let _ = writeln!(
            output,
            "{:<22} {:>12}  {} steps, {} tokens, {} host calls",
            "cost", blank, self.steps, self.tokens, self.host_calls
        );
        let _ = writeln!(
            output,
            "{:<22} {:>12}  {} B retained, peak {} B",
            "output", blank, self.output_bytes, self.peak_output_bytes
        );
        let _ = writeln!(
            output,
            "{:<22} {:>9.3} ms  drains {}",
            "drain",
            millis(self.drain_nanos),
            self.drains
        );
        let _ = writeln!(
            output,
            "{:<22} {:>9.3} ms  batches {}",
            "pool",
            millis(self.pool_nanos),
            self.pool_batches
        );
        output
    }
}

/// Returns nanoseconds as milliseconds.
fn millis(nanos: u64) -> f64 {
    nanos as f64 / 1_000_000.0
}

/// Collects what one build spent on macros.
///
/// The counters are atomics because the collector is shared by every definition
/// and every invocation of one build, and because the expansion phase is meant to
/// run invocations on more than one worker: an atomic accumulator is the shape
/// that survives that change without touching a call site.
pub struct MacroTimings {
    enabled: bool,
    definition_attempts: AtomicU64,
    definitions_compiled: AtomicU64,
    definition_nanos: AtomicU64,
    runs: AtomicU64,
    invocation_nanos: AtomicU64,
    hits: AtomicU64,
    steps: AtomicU64,
    tokens: AtomicU64,
    host_calls: AtomicU64,
    output_bytes: AtomicU64,
    peak_output_bytes: AtomicU64,
    drains: AtomicU64,
    drain_nanos: AtomicU64,
    pool_batches: AtomicU64,
    pool_nanos: AtomicU64,
}

impl MacroTimings {
    /// Creates a collector; a disabled one records nothing.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            definition_attempts: AtomicU64::new(0),
            definitions_compiled: AtomicU64::new(0),
            definition_nanos: AtomicU64::new(0),
            runs: AtomicU64::new(0),
            invocation_nanos: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            steps: AtomicU64::new(0),
            tokens: AtomicU64::new(0),
            host_calls: AtomicU64::new(0),
            output_bytes: AtomicU64::new(0),
            peak_output_bytes: AtomicU64::new(0),
            drains: AtomicU64::new(0),
            drain_nanos: AtomicU64::new(0),
            pool_batches: AtomicU64::new(0),
            pool_nanos: AtomicU64::new(0),
        }
    }

    /// Creates a collector that records nothing.
    ///
    /// Test code lowers packages without a build behind them, and a test that
    /// measures nothing must not have to invent a flag to say so.
    pub fn disabled() -> Self {
        Self::new(false)
    }

    /// Returns whether this build asked for timings.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns the instant a measurement starts at, or `None` when disabled.
    ///
    /// Reading the clock is the only cost of a measured build that a disabled one
    /// does not pay, so it happens here and never inside the recorded body.
    #[inline]
    pub fn start(&self) -> Option<Instant> {
        self.enabled.then(Instant::now)
    }

    /// Records one attempt to compile a definition.
    ///
    /// Every attempt counts, including one that stopped to ask for more bodies
    /// and ran again: the time is what the build spent, not what a definition
    /// averaged. `compiled` says how many of those attempts produced a macro.
    pub fn definition(&self, start: Option<Instant>, compiled: bool) {
        let Some(start) = start else {
            return;
        };
        let nanos = duration_nanos(start);
        self.definition_attempts.fetch_add(1, Ordering::Relaxed);
        self.definition_nanos.fetch_add(nanos, Ordering::Relaxed);
        if compiled {
            self.definitions_compiled.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Records one invocation that ran in the interpreter.
    ///
    /// `cost` is the record's own accounting, so a run and the report it leaves
    /// behind say the same thing; `output_bytes` is what the expansion retains
    /// after it.
    pub fn invocation(&self, start: Option<Instant>, cost: ExpansionCost, output_bytes: u64) {
        let Some(start) = start else {
            return;
        };
        let nanos = duration_nanos(start);
        self.runs.fetch_add(1, Ordering::Relaxed);
        self.invocation_nanos.fetch_add(nanos, Ordering::Relaxed);
        self.steps.fetch_add(cost.steps, Ordering::Relaxed);
        self.tokens.fetch_add(cost.tokens, Ordering::Relaxed);
        self.host_calls
            .fetch_add(cost.host_calls, Ordering::Relaxed);
        self.output_bytes.fetch_add(output_bytes, Ordering::Relaxed);
        self.peak_output_bytes
            .fetch_max(output_bytes, Ordering::Relaxed);
    }

    /// Records one drain of a round's invocations.
    ///
    /// The drain is the wall time a build spends running the round, so it is
    /// the number that shows what more workers buy: the run durations above add
    /// up work, and this one is the wait.
    pub fn drain(&self, start: Option<Instant>) {
        let Some(start) = start else {
            return;
        };
        self.drains.fetch_add(1, Ordering::Relaxed);
        self.drain_nanos
            .fetch_add(duration_nanos(start), Ordering::Relaxed);
    }

    /// Records one batch the pool ran.
    ///
    /// The time is the wall time of the batch, so it falls when the workers
    /// share the runs and rises when they contend: it is the number a reader
    /// compares across worker counts.
    pub fn pool_batch(&self, start: Option<Instant>) {
        let Some(start) = start else {
            return;
        };
        self.pool_batches.fetch_add(1, Ordering::Relaxed);
        self.pool_nanos
            .fetch_add(duration_nanos(start), Ordering::Relaxed);
    }

    /// Records one invocation the memo table answered without running it.
    pub fn hit(&self) {
        if !self.enabled {
            return;
        }
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    /// Reads the counters as one value.
    pub fn snapshot(&self) -> TimingSnapshot {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        TimingSnapshot {
            definition_attempts: load(&self.definition_attempts),
            definitions_compiled: load(&self.definitions_compiled),
            definition_nanos: load(&self.definition_nanos),
            runs: load(&self.runs),
            invocation_nanos: load(&self.invocation_nanos),
            hits: load(&self.hits),
            steps: load(&self.steps),
            tokens: load(&self.tokens),
            host_calls: load(&self.host_calls),
            output_bytes: load(&self.output_bytes),
            peak_output_bytes: load(&self.peak_output_bytes),
            drains: load(&self.drains),
            drain_nanos: load(&self.drain_nanos),
            pool_batches: load(&self.pool_batches),
            pool_nanos: load(&self.pool_nanos),
        }
    }
}

/// Returns the nanoseconds elapsed since `start`.
fn duration_nanos(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{MacroTimings, TimingSnapshot};
    use seal_hir::ExpansionCost;

    fn cost(steps: u64, tokens: u64, host_calls: u64, expansions: u64) -> ExpansionCost {
        ExpansionCost {
            steps,
            tokens,
            host_calls,
            expansions,
        }
    }

    #[test]
    fn a_disabled_collector_records_nothing() {
        let timings = MacroTimings::disabled();
        assert!(timings.start().is_none());
        timings.definition(None, true);
        timings.invocation(None, cost(10, 2, 3, 1), 96);
        timings.hit();
        assert_eq!(timings.snapshot(), TimingSnapshot::default());
    }

    #[test]
    fn an_enabled_collector_accumulates_every_run() {
        let timings = MacroTimings::new(true);
        for _ in 0..3 {
            let start = timings.start();
            timings.invocation(start, cost(100, 4, 7, 1), 192);
        }
        timings.hit();
        timings.hit();
        let snapshot = timings.snapshot();
        assert_eq!(snapshot.runs, 3);
        assert_eq!(snapshot.hits, 2);
        assert_eq!(snapshot.steps, 300);
        assert_eq!(snapshot.tokens, 12);
        assert_eq!(snapshot.host_calls, 21);
        assert_eq!(snapshot.output_bytes, 576);
        assert_eq!(
            snapshot.peak_output_bytes, 192,
            "the peak is the widest run, not the sum"
        );
    }

    #[test]
    fn the_peak_is_the_widest_output() {
        let timings = MacroTimings::new(true);
        for bytes in [64, 512, 128] {
            timings.invocation(timings.start(), cost(1, 1, 1, 1), bytes);
        }
        assert_eq!(timings.snapshot().peak_output_bytes, 512);
    }

    #[test]
    fn a_definition_attempt_counts_but_only_a_compiled_one_is_a_definition() {
        let timings = MacroTimings::new(true);
        timings.definition(timings.start(), false);
        timings.definition(timings.start(), true);
        let snapshot = timings.snapshot();
        assert_eq!(snapshot.definition_attempts, 2);
        assert_eq!(snapshot.definitions_compiled, 1);
    }

    #[test]
    fn the_document_names_every_counter() {
        let mut snapshot = TimingSnapshot {
            definition_attempts: 4,
            definitions_compiled: 3,
            definition_nanos: 1_500_000,
            runs: 9,
            invocation_nanos: 2_250_000,
            hits: 2,
            steps: 1_200,
            tokens: 40,
            host_calls: 88,
            output_bytes: 4_096,
            peak_output_bytes: 512,
            drains: 3,
            drain_nanos: 900_000,
            pool_batches: 2,
            pool_nanos: 700_000,
        };
        assert_eq!(
            snapshot.json(),
            serde_json::json!({
                "definitions": { "attempts": 4, "compiled": 3, "nanos": 1_500_000 },
                "invocations": { "runs": 9, "hits": 2, "nanos": 2_250_000 },
                "cost": { "steps": 1_200, "tokens": 40, "host_calls": 88 },
                "output": { "retained_bytes": 4_096, "peak_bytes": 512 },
                "drains": { "count": 3, "nanos": 900_000 },
                "pool": { "batches": 2, "nanos": 700_000 },
            })
        );
        snapshot.runs = 0;
        assert!(snapshot.report().contains("run-invocations"));
    }

    #[test]
    fn the_report_lines_name_the_work_they_count() {
        let snapshot = TimingSnapshot {
            definition_attempts: 4,
            definitions_compiled: 3,
            definition_nanos: 1_500_000,
            runs: 9,
            invocation_nanos: 2_250_000,
            hits: 2,
            steps: 1_200,
            tokens: 40,
            host_calls: 88,
            output_bytes: 4_096,
            peak_output_bytes: 512,
            drains: 3,
            drain_nanos: 900_000,
            pool_batches: 2,
            pool_nanos: 700_000,
        };
        let report = snapshot.report();
        assert!(report.contains("attempts 4, compiled 3"), "{report}");
        assert!(report.contains("runs 9, hits 2"), "{report}");
        assert!(
            report.contains("1200 steps, 40 tokens, 88 host calls"),
            "{report}"
        );
        assert!(report.contains("4096 B retained, peak 512 B"), "{report}");
        assert!(report.contains("1.500 ms"), "{report}");
    }
}
