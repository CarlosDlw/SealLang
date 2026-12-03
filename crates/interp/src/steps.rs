//! Deterministic step accounting.
//!
//! Constant evaluation charges one step per statement and one per control-flow
//! edge; the VM charges one per block entry, which is the unit its executor
//! loops over. Both use the same limit values and the same counter, so the
//! accounting is deterministic in either engine. The counter is therefore a
//! value with an explicit limit, not a global: two runs cannot share a budget by
//! accident.

/// A saturating step counter with a fixed limit.
///
/// The counter allows exactly `limit` steps. The step after that is refused by
/// [`StepCounter::charge`], which the caller turns into its own limit
/// diagnostic: the counter never knows what a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepCounter {
    limit: u64,
    used: u64,
}

impl StepCounter {
    /// Creates a counter that allows `limit` steps.
    pub const fn new(limit: u64) -> Self {
        Self { limit, used: 0 }
    }

    /// Charges one step and reports whether it is within the limit.
    ///
    /// The counter saturates, so a program that outlives `u64` steps keeps
    /// failing instead of wrapping back into the budget.
    pub fn charge(&mut self) -> bool {
        self.used = self.used.saturating_add(1);
        self.used <= self.limit
    }

    /// Returns how many steps have been charged.
    pub const fn used(&self) -> u64 {
        self.used
    }

    /// Returns the configured limit.
    pub const fn limit(&self) -> u64 {
        self.limit
    }

    /// Returns how many steps remain before the next charge fails.
    pub const fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    /// Reports whether the next charge will fail.
    pub const fn is_exhausted(&self) -> bool {
        self.used >= self.limit
    }
}
