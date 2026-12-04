//! The VM's own resource bounds.
//!
//! Steps and host calls are not here: they belong to the invocation chain, so
//! they are charged by [`seal_supermacro::ChainBudget`] and shared by every run
//! the chain makes. What this type owns is what the machine bounds *for itself*:
//! how many frames it may stack and how many bytes its arena may hold.
//!
//! The numbers are language constants (D8, D18): the same program is accepted or
//! rejected on every machine and at every optimization level.

/// Bounds on one run that are not part of the chain's budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of active frames.
    pub call_depth: usize,
    /// Maximum number of heap bytes live at once in this run's arena.
    pub heap_bytes: u64,
}

impl Limits {
    /// The call-depth limit. It is not configurable: recursion becomes a
    /// diagnostic instead of a stack overflow, and the depth does not depend on
    /// the host's stack size.
    pub const CALL_DEPTH: usize = 128;

    /// The default heap budget of one run, in bytes.
    pub const DEFAULT_HEAP: u64 = 16 * 1024 * 1024;

    /// The ceiling a caller may raise the heap budget to, in bytes.
    pub const CEILING_HEAP: u64 = 256 * 1024 * 1024;

    /// Creates the default bounds.
    pub const fn new() -> Self {
        Self {
            call_depth: Self::CALL_DEPTH,
            heap_bytes: Self::DEFAULT_HEAP,
        }
    }

    /// Returns these bounds with a different heap budget.
    ///
    /// A request above [`Limits::CEILING_HEAP`] is clamped; a zero request is
    /// kept, which is how a test proves that the first allocation is refused.
    pub fn with_heap(self, heap_bytes: u64) -> Self {
        Self {
            heap_bytes: heap_bytes.min(Self::CEILING_HEAP),
            ..self
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}
