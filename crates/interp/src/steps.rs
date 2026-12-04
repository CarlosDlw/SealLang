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
        self.charge_many(1)
    }

    /// Charges `count` steps at once and reports whether they are within the
    /// limit.
    ///
    /// Bulk charging exists for a replayed cost: a cached expansion is not
    /// executed again, but the chain is charged as if it had been, so the
    /// counters a caller observes do not depend on the cache. The whole charge
    /// lands even when it exceeds the limit, which is what makes the refusal
    /// deterministic (the counter saturates and stays exhausted).
    pub fn charge_many(&mut self, count: u64) -> bool {
        self.used = self.used.saturating_add(count);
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

#[cfg(test)]
mod tests {
    use super::StepCounter;

    #[test]
    fn a_bulk_charge_spends_the_whole_count() {
        let mut counter = StepCounter::new(10);
        assert!(counter.charge_many(4));
        assert_eq!(counter.used(), 4);
        assert!(counter.charge_many(6));
        assert_eq!(counter.used(), 10);
    }

    #[test]
    fn a_bulk_charge_past_the_limit_is_refused_and_saturates() {
        let mut counter = StepCounter::new(10);
        assert!(!counter.charge_many(11));
        assert!(counter.is_exhausted());
        assert_eq!(counter.remaining(), 0);
    }

    #[test]
    fn a_zero_charge_changes_nothing() {
        let mut counter = StepCounter::new(1);
        assert!(counter.charge_many(0));
        assert_eq!(counter.used(), 0);
    }

    #[test]
    fn charging_one_matches_a_bulk_charge_of_one() {
        let mut single = StepCounter::new(3);
        let mut bulk = StepCounter::new(3);
        assert_eq!(single.charge(), bulk.charge_many(1));
        assert_eq!(single.used(), bulk.used());
    }
}
