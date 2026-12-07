//! The VM's own resource bounds.
//!
//! Steps and host calls are not here: they belong to the invocation chain, so
//! they are charged by [`seal_supermacro::ChainBudget`] and shared by every run
//! the chain makes. What this type owns is what the machine bounds *for itself*:
//! how many frames it may stack and how many bytes its arena may hold.
//!
//! The heap has one owner above this crate. `seal_supermacro` clamps a
//! declaration to the language ceiling and passes the chain's value here, so the
//! VM applies exactly the budget the language granted — it never silently lowers
//! a value the caller supplied. The numbers are language constants (D8, D18): the
//! same program is accepted or rejected on every machine and at every
//! optimization level.

/// Bounds on one run that are not part of the chain's budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of active frames.
    pub call_depth: usize,
    /// Maximum number of heap bytes live at once in this run's arena.
    ///
    /// The value comes from the chain's budget; it is a language-bounded grant,
    /// not a machine limit.
    pub heap_bytes: u64,
}

impl Limits {
    /// The call-depth limit. It is not configurable: recursion becomes a
    /// diagnostic instead of a stack overflow, and the depth does not depend on
    /// the host's stack size.
    pub const CALL_DEPTH: usize = 128;

    /// The default heap budget of one run, in bytes.
    ///
    /// A caller that owns a chain passes the chain's heap budget instead; this
    /// value is what a standalone run (a test or an embedder) gets.
    pub const DEFAULT_HEAP: u64 = 16 * 1024 * 1024;

    /// Creates the default bounds.
    pub const fn new() -> Self {
        Self {
            call_depth: Self::CALL_DEPTH,
            heap_bytes: Self::DEFAULT_HEAP,
        }
    }

    /// Returns these bounds with a different heap budget.
    ///
    /// The value is used as given. The caller supplies a value the language
    /// already bounded — the chain's effective heap limit — so clamping here
    /// would make the same declaration mean different things at different
    /// layers. A zero request is kept, which is how a test proves that the first
    /// allocation is refused.
    pub const fn with_heap(self, heap_bytes: u64) -> Self {
        Self { heap_bytes, ..self }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}
