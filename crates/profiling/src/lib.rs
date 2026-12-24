//! Phase timing.
//!
//! Performance work needs evidence. Every compiler phase is wrapped in
//! [`Profiler::time`], and `--time-passes` prints the report. When profiling is
//! disabled the wrapper only costs a relaxed atomic load.
//!
//! Timings are stored as one aggregate per phase name. Recording a phase
//! updates its count, total, and extremes in place, so per-body phases do not
//! retain one heap-backed record per invocation and the report never prints
//! thousands of lines for the same phase.

#![warn(missing_docs)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// One measured phase invocation.
#[derive(Clone, Debug)]
pub struct PhaseRecord {
    /// Phase name.
    pub name: &'static str,
    /// Wall-clock duration.
    pub duration: Duration,
}

/// Aggregated timings for one phase name.
///
/// The report groups every invocation of a phase into one row: phases that run
/// once per body or per file would otherwise print thousands of lines, and the
/// counts are what tell whether a total comes from one slow invocation or from
/// many small ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseAggregate {
    /// Phase name.
    pub name: &'static str,
    /// Number of recorded invocations.
    pub count: usize,
    /// Sum of every invocation.
    pub total: Duration,
    /// Fastest invocation.
    pub min: Duration,
    /// Slowest invocation.
    pub max: Duration,
}

/// Collects phase timings.
#[derive(Debug)]
pub struct Profiler {
    enabled: AtomicBool,
    phases: Mutex<BTreeMap<&'static str, PhaseAggregate>>,
}

impl Profiler {
    /// Creates a profiler; when disabled, `time` does not record anything.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            phases: Mutex::new(BTreeMap::new()),
        }
    }

    /// Creates a disabled profiler.
    pub fn disabled() -> Self {
        Self::new(false)
    }

    /// Returns `true` if timing is enabled.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Runs `body`, recording its duration under `name`.
    pub fn time<T>(&self, name: &'static str, body: impl FnOnce() -> T) -> T {
        if !self.is_enabled() {
            return body();
        }
        let start = Instant::now();
        let result = body();
        self.record(name, start.elapsed());
        result
    }

    /// Records an externally measured duration.
    pub fn record(&self, name: &'static str, duration: Duration) {
        let mut phases = self
            .phases
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match phases.get_mut(name) {
            Some(aggregate) => {
                aggregate.count += 1;
                aggregate.total += duration;
                aggregate.min = aggregate.min.min(duration);
                aggregate.max = aggregate.max.max(duration);
            }
            None => {
                phases.insert(
                    name,
                    PhaseAggregate {
                        name,
                        count: 1,
                        total: duration,
                        min: duration,
                        max: duration,
                    },
                );
            }
        }
    }

    /// Returns one record per phase with its total duration, slowest first.
    ///
    /// The aggregate report consumes [`Self::aggregates`] directly; this view
    /// keeps the original record shape for callers that only need the phases
    /// ordered by cost.
    pub fn snapshot(&self) -> Vec<PhaseRecord> {
        let mut records: Vec<PhaseRecord> = self
            .aggregates()
            .into_iter()
            .map(|aggregate| PhaseRecord {
                name: aggregate.name,
                duration: aggregate.total,
            })
            .collect();
        records.sort_by(|left, right| {
            right
                .duration
                .cmp(&left.duration)
                .then_with(|| left.name.cmp(right.name))
        });
        records
    }

    /// Returns one aggregate per phase name, slowest total first.
    ///
    /// Names are ordered by total duration descending and then by name, so the
    /// output is deterministic regardless of the order invocations finished
    /// in, including when workers record the same phase concurrently.
    pub fn aggregates(&self) -> Vec<PhaseAggregate> {
        let phases = self
            .phases
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut aggregates: Vec<PhaseAggregate> = phases.values().cloned().collect();
        aggregates.sort_by(|left, right| {
            right
                .total
                .cmp(&left.total)
                .then_with(|| left.name.cmp(right.name))
        });
        aggregates
    }

    /// Removes all records.
    pub fn clear(&self) {
        self.phases
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    /// Renders a human-readable report, one row per phase.
    pub fn report(&self) -> String {
        let aggregates = self.aggregates();
        if aggregates.is_empty() {
            return "no phase timings recorded\n".to_owned();
        }
        let mut output = String::new();
        let _ = writeln!(
            output,
            "{:<28} {:>7} {:>12} {:>12} {:>12}",
            "phase", "count", "total", "min", "max"
        );
        for aggregate in &aggregates {
            let millis = |duration: Duration| duration.as_secs_f64() * 1_000.0;
            let _ = writeln!(
                output,
                "{:<28} {:>7} {:>10.3} ms {:>10.3} ms {:>10.3} ms",
                aggregate.name,
                aggregate.count,
                millis(aggregate.total),
                millis(aggregate.min),
                millis(aggregate.max)
            );
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Profiler;

    #[test]
    fn disabled_profiler_does_not_record() {
        let profiler = Profiler::disabled();
        let value = profiler.time("phase", || 41 + 1);
        assert_eq!(value, 42);
        assert!(profiler.snapshot().is_empty());
        assert!(profiler.report().contains("no phase timings"));
    }

    #[test]
    fn enabled_profiler_records_the_phase() {
        let profiler = Profiler::new(true);
        profiler.time("parse", || ());
        let snapshot = profiler.snapshot();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].name, "parse");
        assert!(profiler.report().contains("parse"));
    }

    #[test]
    fn records_are_sorted_slowest_first() {
        let profiler = Profiler::new(true);
        profiler.record("fast", Duration::from_micros(1));
        profiler.record("slow", Duration::from_millis(10));
        profiler.record("medium", Duration::from_millis(5));
        let names: Vec<_> = profiler
            .snapshot()
            .into_iter()
            .map(|record| record.name)
            .collect();
        assert_eq!(names, vec!["slow", "medium", "fast"]);
    }

    #[test]
    fn clear_removes_records() {
        let profiler = Profiler::new(true);
        profiler.record("phase", Duration::from_millis(1));
        profiler.clear();
        assert!(profiler.snapshot().is_empty());
        assert!(profiler.aggregates().is_empty());
    }

    #[test]
    fn aggregates_group_by_name_with_count_sum_min_and_max() {
        let profiler = Profiler::new(true);
        profiler.record("typeck-body", Duration::from_millis(4));
        profiler.record("typeck-body", Duration::from_millis(1));
        profiler.record("typeck-body", Duration::from_millis(7));
        profiler.record("borrowck", Duration::from_millis(20));
        let aggregates = profiler.aggregates();
        assert_eq!(aggregates.len(), 2);
        assert_eq!(aggregates[0].name, "borrowck");
        let body = &aggregates[1];
        assert_eq!(body.name, "typeck-body");
        assert_eq!(body.count, 3);
        assert_eq!(body.total, Duration::from_millis(12));
        assert_eq!(body.min, Duration::from_millis(1));
        assert_eq!(body.max, Duration::from_millis(7));
    }

    #[test]
    fn repeated_phase_keeps_one_snapshot_record_with_the_total() {
        let profiler = Profiler::new(true);
        profiler.record("typeck-body", Duration::from_millis(2));
        profiler.record("typeck-body", Duration::from_millis(3));
        let snapshot = profiler.snapshot();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].name, "typeck-body");
        assert_eq!(snapshot[0].duration, Duration::from_millis(5));
    }

    #[test]
    fn report_prints_one_row_per_phase() {
        let profiler = Profiler::new(true);
        for millis in 1..=5 {
            profiler.record("typeck-body", Duration::from_millis(millis));
        }
        profiler.record("borrowck", Duration::from_millis(30));
        let report = profiler.report();
        assert_eq!(report.matches("typeck-body").count(), 1);
        assert!(report.contains("total"));
        assert!(report.contains("min"));
        assert!(report.contains("max"));
        let borrowck_line = report
            .lines()
            .find(|line| line.starts_with("borrowck"))
            .expect("borrowck row is present");
        assert!(borrowck_line.contains(" 1 "));
        let body_line = report
            .lines()
            .find(|line| line.starts_with("typeck-body"))
            .expect("body row is present");
        assert!(body_line.contains(" 5 "));
        assert!(borrowck_line.lines().count() == 1);
        let borrowck_position = report.find("borrowck").expect("row exists");
        let body_position = report.find("typeck-body").expect("row exists");
        assert!(
            borrowck_position < body_position,
            "the slowest total is printed first"
        );
    }

    #[test]
    fn report_order_is_deterministic_for_equal_totals() {
        let profiler = Profiler::new(true);
        profiler.record("zeta", Duration::from_millis(5));
        profiler.record("alpha", Duration::from_millis(5));
        let names: Vec<_> = profiler
            .aggregates()
            .into_iter()
            .map(|aggregate| aggregate.name)
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
    }
}
