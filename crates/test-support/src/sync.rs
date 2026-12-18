//! Deterministic synchronization utilities for concurrency tests.
//!
//! Tests use these gates, latches, and barriers instead of sleeping to wait for
//! another thread. Every wait has a timeout variant so a broken test fails with
//! a clear result instead of hanging.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct GateInner {
    open: Mutex<bool>,
    ready: Condvar,
}

/// A reusable one-way gate that starts closed and opens for every waiter.
#[derive(Clone)]
pub struct Gate {
    inner: Arc<GateInner>,
}

impl Gate {
    /// Creates a closed gate.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(GateInner {
                open: Mutex::new(false),
                ready: Condvar::new(),
            }),
        }
    }

    /// Opens the gate and wakes every waiter.
    pub fn open(&self) {
        let mut open = self
            .inner
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *open = true;
        self.inner.ready.notify_all();
    }

    /// Returns whether the gate is open.
    pub fn is_open(&self) -> bool {
        *self
            .inner
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Blocks until the gate opens.
    pub fn wait(&self) {
        let mut open = self
            .inner
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*open {
            open = self
                .inner
                .ready
                .wait(open)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Waits for the gate to open, or returns `false` after `timeout`.
    pub fn wait_for(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut open = self
            .inner
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*open {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = self
                .inner
                .ready
                .wait_timeout(open, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            open = guard;
            if result.timed_out() && !*open {
                return false;
            }
        }
        true
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

struct LatchInner {
    remaining: Mutex<usize>,
    ready: Condvar,
}

/// A countdown latch that releases every waiter when the count reaches zero.
#[derive(Clone)]
pub struct Latch {
    inner: Arc<LatchInner>,
}

impl Latch {
    /// Creates a latch that releases after `count` decrements.
    pub fn new(count: usize) -> Self {
        Self {
            inner: Arc::new(LatchInner {
                remaining: Mutex::new(count),
                ready: Condvar::new(),
            }),
        }
    }

    /// Decrements the count, releasing waiters at zero.
    pub fn count_down(&self) {
        let mut remaining = self
            .inner
            .remaining
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *remaining > 0 {
            *remaining -= 1;
        }
        if *remaining == 0 {
            self.inner.ready.notify_all();
        }
    }

    /// Returns the current count.
    pub fn remaining(&self) -> usize {
        *self
            .inner
            .remaining
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Blocks until the count reaches zero.
    pub fn wait(&self) {
        let mut remaining = self
            .inner
            .remaining
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *remaining > 0 {
            remaining = self
                .inner
                .ready
                .wait(remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Waits for the count to reach zero, or returns `false` after `timeout`.
    pub fn wait_for(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut remaining = self
            .inner
            .remaining
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *remaining > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let (guard, result) = self
                .inner
                .ready
                .wait_timeout(remaining, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            remaining = guard;
            if result.timed_out() && *remaining > 0 {
                return false;
            }
        }
        true
    }
}

struct BarrierState {
    arrived: usize,
    generation: u64,
}

struct BarrierInner {
    parties: usize,
    state: Mutex<BarrierState>,
    ready: Condvar,
}

/// A cyclic barrier that releases a group of `parties` threads together.
#[derive(Clone)]
pub struct Barrier {
    inner: Arc<BarrierInner>,
}

impl Barrier {
    /// Creates a barrier for `parties` threads.
    ///
    /// # Panics
    ///
    /// Panics when `parties` is zero.
    pub fn new(parties: usize) -> Self {
        assert!(parties > 0, "a barrier needs at least one party");
        Self {
            inner: Arc::new(BarrierInner {
                parties,
                state: Mutex::new(BarrierState {
                    arrived: 0,
                    generation: 0,
                }),
                ready: Condvar::new(),
            }),
        }
    }

    /// Blocks until all parties arrive and returns the completed generation.
    pub fn wait(&self) -> u64 {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = state.generation;
        state.arrived += 1;
        if state.arrived == self.inner.parties {
            state.arrived = 0;
            state.generation += 1;
            self.inner.ready.notify_all();
            return generation;
        }
        while state.generation == generation {
            state = self
                .inner
                .ready
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        generation
    }

    /// Waits for all parties, or withdraws and returns `None` after `timeout`.
    pub fn wait_for(&self, timeout: Duration) -> Option<u64> {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = state.generation;
        state.arrived += 1;
        if state.arrived == self.inner.parties {
            state.arrived = 0;
            state.generation += 1;
            self.inner.ready.notify_all();
            return Some(generation);
        }
        loop {
            if state.generation != generation {
                return Some(generation);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.arrived = state.arrived.saturating_sub(1);
                return None;
            }
            let (guard, result) = self
                .inner
                .ready
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if result.timed_out() && state.generation == generation {
                state.arrived = state.arrived.saturating_sub(1);
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::{Barrier, Gate, Latch};

    #[test]
    fn a_gate_releases_a_waiting_thread_when_opened() {
        let gate = Gate::new();
        let waiter = gate.clone();
        let (started_tx, started_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let _ = started_tx.send(());
            waiter.wait();
            7
        });
        started_rx.recv().expect("thread started");
        assert!(!gate.is_open());
        assert!(!gate.wait_for(Duration::from_millis(5)));
        gate.open();
        assert_eq!(handle.join().expect("waiter joins"), 7);
    }

    #[test]
    fn a_latch_releases_after_all_decrements() {
        let latch = Latch::new(2);
        assert_eq!(latch.remaining(), 2);
        latch.count_down();
        assert!(!latch.wait_for(Duration::from_millis(5)));
        latch.count_down();
        assert!(latch.wait_for(Duration::from_millis(100)));
        assert_eq!(latch.remaining(), 0);
    }

    #[test]
    fn a_barrier_releases_two_parties_and_recycles() {
        let barrier = Barrier::new(2);
        let other = barrier.clone();
        let handle = thread::spawn(move || {
            let first = other.wait();
            let second = other.wait();
            (first, second)
        });
        let first = barrier.wait();
        let second = barrier.wait();
        assert_eq!(first, 0);
        assert_eq!(second, 1);
        assert_eq!(handle.join().expect("party joins"), (0, 1));
    }
}
