//! Opt-in bounded per-request stage traces.
//!
//! When tracing is disabled, [`record`] returns after one atomic load. When it
//! is enabled, a [`TraceScope`] collects up to [`MAX_TRACE_EVENTS`] stage
//! samples on the current thread; dropping the outermost scope stores at most
//! [`MAX_TRACE_RECORDS`] traces in a bounded ring that [`drain_traces`] empties.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::{Stage, nanos, stage_name};

/// The most stage samples one trace keeps.
pub(crate) const MAX_TRACE_EVENTS: usize = 128;

/// The most completed traces kept until drained.
pub(crate) const MAX_TRACE_RECORDS: usize = 64;

static ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    static EVENTS: RefCell<Vec<TraceSample>> = const { RefCell::new(Vec::new()) };
}

static TRACES: Mutex<VecDeque<TraceRecord>> = Mutex::new(VecDeque::new());

/// One timed stage sample inside a trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceSample {
    /// The stage name.
    pub stage: &'static str,
    /// The duration in nanoseconds.
    pub ns: u64,
}

/// A completed per-thread trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceRecord {
    /// The label passed to [`TraceScope::new`].
    pub label: &'static str,
    /// The samples in completion order.
    pub events: Vec<TraceSample>,
}

/// Enables or disables detailed per-request tracing.
pub fn set_trace_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Returns whether tracing is enabled.
pub fn trace_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Starts a trace scope on the current thread.
///
/// Nested scopes keep the outer scope's trace; only the outermost scope stores
/// a record when dropped. When tracing is disabled this is a zero-cost no-op.
pub struct TraceScope {
    label: &'static str,
    outer: bool,
}

impl TraceScope {
    /// Enters a trace scope named `label`.
    pub fn new(label: &'static str) -> Self {
        if !trace_enabled() {
            return Self {
                label,
                outer: false,
            };
        }
        let outer = DEPTH.with(|depth| {
            let current = depth.get();
            depth.set(current + 1);
            current == 0
        });
        if outer {
            EVENTS.with(|events| events.borrow_mut().clear());
        }
        Self { label, outer }
    }
}

impl Drop for TraceScope {
    fn drop(&mut self) {
        if !trace_enabled() {
            return;
        }
        let remaining = DEPTH.with(|depth| {
            let current = depth.get().saturating_sub(1);
            depth.set(current);
            current
        });
        if self.outer && remaining == 0 {
            let events = EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()));
            let mut traces = TRACES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if traces.len() >= MAX_TRACE_RECORDS {
                traces.pop_front();
            }
            traces.push_back(TraceRecord {
                label: self.label,
                events,
            });
        }
    }
}

/// Records one sample into the current thread's trace, when active.
pub(crate) fn record(stage: Stage, ns: u64) {
    if !trace_enabled() {
        return;
    }
    DEPTH.with(|depth| {
        if depth.get() == 0 {
            return;
        }
        EVENTS.with(|events| {
            let mut events = events.borrow_mut();
            if events.len() < MAX_TRACE_EVENTS {
                events.push(TraceSample {
                    stage: stage_name(stage),
                    ns,
                });
            }
        });
    });
}

/// Drains every stored trace, oldest first.
pub fn drain_traces() -> Vec<TraceRecord> {
    if !trace_enabled() {
        return Vec::new();
    }
    let mut traces = TRACES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    traces.drain(..).collect()
}

/// Clears stored traces and thread-local samples.
pub(crate) fn clear() {
    TRACES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    DEPTH.with(|depth| depth.set(0));
    EVENTS.with(|events| events.borrow_mut().clear());
}

/// Records one stage duration into the active trace; exposed for tests.
pub fn record_duration(stage: Stage, duration: Duration) {
    record(stage, nanos(duration));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        MAX_TRACE_EVENTS, MAX_TRACE_RECORDS, TraceScope, drain_traces, record_duration,
        set_trace_enabled, trace_enabled,
    };
    use crate::{Stage, record_stage, reset};

    #[test]
    fn disabled_tracing_collects_nothing() {
        reset();
        set_trace_enabled(false);
        assert!(!trace_enabled());
        {
            let _scope = TraceScope::new("test");
            record_stage(Stage::Parse, Duration::from_micros(1));
        }
        assert!(drain_traces().is_empty());
        set_trace_enabled(false);
    }

    #[test]
    fn enabled_tracing_captures_the_outer_scope() {
        reset();
        set_trace_enabled(true);
        {
            let _outer = TraceScope::new("outer");
            record_duration(Stage::Parse, Duration::from_micros(2));
            {
                let _inner = TraceScope::new("inner");
                record_duration(Stage::Header, Duration::from_micros(3));
            }
            record_duration(Stage::Body, Duration::from_micros(4));
        }
        let traces = drain_traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].label, "outer");
        let names: Vec<_> = traces[0].events.iter().map(|sample| sample.stage).collect();
        assert_eq!(names, vec!["parse", "header", "body"]);
        assert_eq!(traces[0].events[1].ns, 3_000);
        assert!(drain_traces().is_empty());
        set_trace_enabled(false);
    }

    #[test]
    fn trace_events_and_records_are_bounded() {
        reset();
        set_trace_enabled(true);
        {
            let _scope = TraceScope::new("bounded");
            for _ in 0..MAX_TRACE_EVENTS + 10 {
                record_duration(Stage::Parse, Duration::from_nanos(1));
            }
        }
        let traces = drain_traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].events.len(), MAX_TRACE_EVENTS);
        for _ in 0..MAX_TRACE_RECORDS + 5 {
            let _scope = TraceScope::new("ring");
        }
        let traces = drain_traces();
        assert_eq!(traces.len(), MAX_TRACE_RECORDS);
        set_trace_enabled(false);
    }
}
