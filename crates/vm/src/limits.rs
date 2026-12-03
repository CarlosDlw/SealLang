//! The VM's resource bounds.
//!
//! The numbers are language constants (D8, D18): the same program is accepted or
//! rejected on every machine and at every optimization level. A macro may lower
//! its own budget, never raise it above the ceiling.

/// Deterministic bounds on one expansion chain's execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of basic-block entries across the whole chain.
    pub steps: u64,
    /// Maximum number of active frames.
    pub call_depth: usize,
}

impl Limits {
    /// The default number of steps one chain may execute.
    pub const DEFAULT_STEPS: u64 = 10_000_000;

    /// The ceiling a macro may raise its step budget to.
    pub const CEILING_STEPS: u64 = 100_000_000;

    /// The call-depth limit. It is not configurable: recursion becomes a
    /// diagnostic instead of a stack overflow, and the depth does not depend on
    /// the host's stack size.
    pub const CALL_DEPTH: usize = 128;

    /// Creates limits with `steps` steps, clamped to the ceiling.
    pub fn new(steps: u64) -> Self {
        Self {
            steps: steps.min(Self::CEILING_STEPS),
            call_depth: Self::CALL_DEPTH,
        }
    }

    /// Returns these limits with a lower step budget.
    ///
    /// A request above [`Limits::CEILING_STEPS`] is clamped, and a zero request is
    /// kept: it makes the first block entry fail, which is how a test proves the
    /// limit is checked before the work.
    pub fn with_steps(self, steps: u64) -> Self {
        Self {
            steps: steps.min(Self::CEILING_STEPS),
            ..self
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(Self::DEFAULT_STEPS)
    }
}
