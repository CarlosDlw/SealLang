//! The budget one invocation chain may spend.
//!
//! A macro runs inside the compiler, so every resource it touches needs a bound
//! that belongs to the *chain* rather than to a single invocation: a macro that
//! calls another macro must not get a fresh allowance at every level, or a
//! recursive shape with a changing input would terminate only by exhausting the
//! machine. One [`ChainBudget`] is therefore created where a chain starts and
//! passed down by reference.
//!
//! The counters here are the ones a run spends: steps, emitted tokens, dispatched
//! host calls, and the logical heap the chain holds. Depth and the number of
//! invocations belong to [`crate::chain`], because the frame stack is what answers
//! them. Both halves receive the same [`BudgetLimits`] value when the chain is
//! created, and neither half can be retuned afterwards.
//!
//! Steps come from the shared core's [`StepCounter`] — the same counter
//! constant evaluation uses — so both engines charge by the same rule even
//! though they loop over different units. The remaining counters are written
//! here, and each one saturates: a budget that has reached its limit keeps
//! refusing instead of wrapping back to zero.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use seal_interp::StepCounter;

/// The resource a charge was refused for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BudgetKind {
    /// Executed steps.
    Steps,
    /// Tokens a macro emitted.
    EmittedTokens,
    /// Host operations dispatched.
    HostCalls,
    /// Bytes a macro made the compiler hold.
    HeapBytes,
    /// Open invocations in this chain.
    Depth,
    /// Invocations in this chain, nested ones included.
    Expansions,
    /// Cooperative cancellation requested by the session or its watchdog.
    Cancelled,
}

impl BudgetKind {
    /// Returns the operation's name in trace output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Steps => "steps",
            Self::EmittedTokens => "emitted tokens",
            Self::HostCalls => "host calls",
            Self::HeapBytes => "heap bytes",
            Self::Depth => "expansion depth",
            Self::Expansions => "expansions",
            Self::Cancelled => "cancellation",
        }
    }
}

/// The bounds of one chain.
///
/// The values are the design's: a million emitted tokens, 4 096 invocations, a
/// chain of 128 open invocations, a 256 MiB heap, and ten million steps, which
/// is the same step limit constant evaluation uses. A caller that needs
/// different bounds builds them, because a budget is a value and never a global.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetLimits {
    /// Maximum number of executed steps.
    pub steps: u64,
    /// Maximum number of tokens emitted by the chain.
    pub emitted_tokens: u64,
    /// Maximum number of host operations dispatched.
    pub host_calls: u64,
    /// Maximum number of live heap bytes the chain may hold at its peak.
    pub heap_bytes: u64,
    /// Maximum number of open invocations.
    pub depth: u32,
    /// Maximum number of invocations in the chain.
    pub expansions: u32,
}

impl BudgetLimits {
    /// The default number of steps one chain may execute.
    pub const DEFAULT_STEPS: u64 = 10_000_000;

    /// The ceiling a chain's heap budget may be raised to.
    ///
    /// The invoking package may lower a declaration's heap; nothing can raise it
    /// above this value. The VM's arena takes the chain's value directly, so this
    /// constant is the one owner of the ceiling (`D5`).
    pub const CEILING_HEAP_BYTES: u64 = 1024 * 1024 * 1024;

    /// The ceiling a chain's step budget may be raised to.
    ///
    /// A macro may lower its own budget; the invocation that builds the chain
    /// clamps a request above this number, so no declaration can buy unbounded
    /// execution by asking for it.
    pub const CEILING_STEPS: u64 = 100_000_000;

    /// The default number of tokens one chain may emit.
    pub const DEFAULT_EMITTED_TOKENS: u64 = 1_000_000;

    /// The number of host operations one chain may dispatch.
    pub const DEFAULT_HOST_CALLS: u64 = 1_000_000;

    /// The expansion depth of one chain.
    pub const DEFAULT_DEPTH: u32 = 128;

    /// The default number of live heap bytes one chain may hold at its peak.
    ///
    /// This is the declaration's default too: a macro that does not write a
    /// budget receives exactly this much, so the builder default and the language
    /// default cannot drift apart.
    pub const DEFAULT_HEAP: u64 = 256 * 1024 * 1024;

    /// The number of invocations one chain may run.
    pub const DEFAULT_EXPANSIONS: u32 = 4_096;
}

impl Default for BudgetLimits {
    fn default() -> Self {
        Self {
            steps: Self::DEFAULT_STEPS,
            emitted_tokens: Self::DEFAULT_EMITTED_TOKENS,
            host_calls: Self::DEFAULT_HOST_CALLS,
            heap_bytes: Self::DEFAULT_HEAP,
            depth: Self::DEFAULT_DEPTH,
            expansions: Self::DEFAULT_EXPANSIONS,
        }
    }
}

/// A charge that exceeded one of the chain's bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetExhausted {
    /// The resource that ran out.
    pub kind: BudgetKind,
    /// The bound it ran out of.
    pub limit: u64,
    /// What the chain had reached when the charge was refused.
    ///
    /// A diagnostic names both numbers: the limit tells the author which knob
    /// binds, and the observed value tells them how far the run went. For a
    /// heap refusal this is the peak, which is the number the budget tracks.
    pub observed: u64,
}

/// A cost another invocation already paid, replayed on a cache hit.
///
/// A hit does not execute the macro again, but the chain is charged as if it
/// had: the counters a caller observes must not depend on whether the query
/// database had the value. The invocation that observes the hit is entered once
/// by the caller, so `expansions` is the number of *nested* invocations the
/// recorded run entered; the caller charges it to the chain separately from the
/// step, token, and host-call counters here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charge {
    /// Steps the recorded run executed.
    pub steps: u64,
    /// Tokens the recorded run emitted.
    pub tokens: u64,
    /// Host operations the recorded run dispatched.
    pub host_calls: u64,
    /// Nested invocations the recorded run entered.
    pub expansions: u32,
}

/// One chain's allowance and its spending.
#[derive(Clone, Debug)]
pub struct ChainBudget {
    limits: BudgetLimits,
    steps: StepCounter,
    emitted_tokens: u64,
    host_calls: u64,
    /// The high-water mark of live heap bytes, never a sum of allocations.
    heap_peak: u64,
    refused: Option<BudgetKind>,
    /// The session's cancellation flag, when the budget observes one.
    ///
    /// Cancellation is a chain resource: a run that has been cancelled stops at
    /// its next step or host call, and every nested run of the chain observes
    /// the same flag. A budget without one (a unit test or an embedder) simply
    /// never refuses for cancellation.
    cancellation: Option<Arc<AtomicBool>>,
}

impl ChainBudget {
    /// Creates a budget with `limits` and nothing spent.
    ///
    /// This is the only way to set the limits. A chain's allowance is decided by
    /// the declaration that opens it, and a nested invocation cannot raise or
    /// lower it.
    pub fn new(limits: BudgetLimits) -> Self {
        Self {
            limits,
            steps: StepCounter::new(limits.steps),
            emitted_tokens: 0,
            host_calls: 0,
            heap_peak: 0,
            refused: None,
            cancellation: None,
        }
    }

    /// Makes this budget observe `flag` for cooperative cancellation.
    ///
    /// The flag is shared with the session and its watchdog, so the watchdog
    /// only stores a boolean and never calls into the compiler. The next step or
    /// host-call charge after the store refuses the chain.
    pub fn observe_cancellation(&mut self, flag: Arc<AtomicBool>) {
        self.cancellation = Some(flag);
    }

    /// Returns the bounds this budget enforces.
    pub const fn limits(&self) -> BudgetLimits {
        self.limits
    }

    /// Returns the kind that was refused first, if any.
    ///
    /// The first refusal is remembered so a caller can report one diagnostic per
    /// chain instead of one per level: a body that ran out of steps runs out at
    /// every level above it too, and repeating that is noise.
    pub fn refused(&self) -> Option<BudgetKind> {
        self.refused.or_else(|| {
            self.cancellation_requested()
                .then_some(BudgetKind::Cancelled)
        })
    }

    /// Charges one executed step.
    pub fn charge_step(&mut self) -> Result<(), BudgetExhausted> {
        self.charge_steps(1)
    }

    /// Charges `count` executed steps at once.
    ///
    /// Bulk charging exists because the engine counts its own steps and settles
    /// them at the points where the count becomes observable: a host call, the
    /// end of a run, or the limit itself. The count is charged whole, so the
    /// engine must never send a count that crosses the limit — it stops at the
    /// limit and calls [`ChainBudget::refuse_steps`] for the step that did not
    /// run.
    pub fn charge_steps(&mut self, count: u64) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::Steps) {
            return Err(refused);
        }
        if !self.steps.charge_many(count) {
            return Err(self.refuse(BudgetKind::Steps));
        }
        Ok(())
    }

    /// Records that the step limit stopped the run.
    ///
    /// The step past the limit never runs, so it is never charged: the counters
    /// keep reporting exactly the steps that ran, which is the bound the
    /// diagnostic names. The refusal is still remembered, so every level above this
    /// one reports the same reason.
    pub fn refuse_steps(&mut self) -> BudgetExhausted {
        self.refused.get_or_insert(BudgetKind::Steps);
        self.exhausted_error(BudgetKind::Steps)
    }

    /// Charges `count` emitted tokens.
    pub fn charge_tokens(&mut self, count: u64) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::EmittedTokens) {
            return Err(refused);
        }
        self.emitted_tokens = self.emitted_tokens.saturating_add(count);
        if self.emitted_tokens > self.limits.emitted_tokens {
            return Err(self.refuse(BudgetKind::EmittedTokens));
        }
        Ok(())
    }

    /// Charges one dispatched host operation.
    pub fn charge_host_call(&mut self) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::HostCalls) {
            return Err(refused);
        }
        self.host_calls = self.host_calls.saturating_add(1);
        if self.host_calls > self.limits.host_calls {
            return Err(self.refuse(BudgetKind::HostCalls));
        }
        Ok(())
    }

    /// Charges a cost another invocation already paid.
    ///
    /// The charges land in the same order a run produces them, and a refusal
    /// names the resource that ran out first. The step count is charged in bulk
    /// because replaying a million steps must not cost a million calls. Nested
    /// invocations are charged to [`crate::ChainHandle::charge_expansions`],
    /// which is the stack that owns the count.
    pub fn charge_record(&mut self, charge: Charge) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::Steps) {
            return Err(refused);
        }
        if !self.steps.charge_many(charge.steps) {
            return Err(self.refuse(BudgetKind::Steps));
        }
        self.charge_tokens(charge.tokens)?;
        self.host_calls = self.host_calls.saturating_add(charge.host_calls);
        if self.host_calls > self.limits.host_calls {
            return Err(self.refuse(BudgetKind::HostCalls));
        }
        Ok(())
    }

    /// Observes `live` bytes of heap the chain currently holds.
    ///
    /// The charge is a peak, not a sum: a macro that allocates a hundred
    /// megabytes, releases them, and allocates ten more holds ten, not a hundred
    /// and ten. The caller reports the live set after each run (the arena's peak
    /// plus the tokens the chain retains), and this method keeps the high-water
    /// mark and checks it against the chain's allowance.
    pub fn observe_heap(&mut self, live: u64) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::HeapBytes) {
            return Err(refused);
        }
        self.heap_peak = self.heap_peak.max(live);
        if self.heap_peak > self.limits.heap_bytes {
            return Err(self.refuse(BudgetKind::HeapBytes));
        }
        Ok(())
    }

    /// Returns how many steps the chain has spent.
    pub const fn steps_used(&self) -> u64 {
        self.steps.used()
    }

    /// Returns how many tokens the chain has emitted.
    pub const fn tokens_emitted(&self) -> u64 {
        self.emitted_tokens
    }

    /// Returns how many host operations the chain has dispatched.
    pub const fn host_calls(&self) -> u64 {
        self.host_calls
    }

    /// Returns the chain's heap high-water mark.
    pub const fn heap_peak(&self) -> u64 {
        self.heap_peak
    }

    /// Returns the refusal a charge of `kind` must answer with, if any.
    ///
    /// A chain that was refused once stays refused, and it answers with the kind
    /// that was refused first: the caller reports one diagnostic per chain, and a
    /// body that ran out of steps runs out at every level above it too.
    fn already_refused(&self, kind: BudgetKind) -> Option<BudgetExhausted> {
        if let Some(refused) = self.refused {
            return Some(self.exhausted_error(refused));
        }
        // Cancellation is checked before the resource that happened to charge
        // next: the build stopped because the session asked it to, not because
        // its step or host-call counter happened to be the one that noticed.
        if self.cancellation_requested() {
            return Some(self.exhausted_error(BudgetKind::Cancelled));
        }
        let exceeded = match kind {
            BudgetKind::Steps => self.steps.is_exhausted(),
            BudgetKind::EmittedTokens => self.emitted_tokens > self.limits.emitted_tokens,
            BudgetKind::HostCalls => self.host_calls > self.limits.host_calls,
            BudgetKind::HeapBytes => self.heap_peak > self.limits.heap_bytes,
            BudgetKind::Depth | BudgetKind::Expansions | BudgetKind::Cancelled => false,
        };
        exceeded.then(|| self.exhausted_error(kind))
    }

    fn refuse(&mut self, kind: BudgetKind) -> BudgetExhausted {
        self.refused.get_or_insert(kind);
        self.exhausted_error(kind)
    }

    /// Returns the shared handle that owns this budget.
    pub fn shared(self) -> BudgetHandle {
        BudgetHandle::new(self)
    }

    fn exhausted_error(&self, kind: BudgetKind) -> BudgetExhausted {
        let limit = match kind {
            BudgetKind::Steps => self.limits.steps,
            BudgetKind::EmittedTokens => self.limits.emitted_tokens,
            BudgetKind::HostCalls => self.limits.host_calls,
            BudgetKind::HeapBytes => self.limits.heap_bytes,
            BudgetKind::Depth => u64::from(self.limits.depth),
            BudgetKind::Expansions => u64::from(self.limits.expansions),
            BudgetKind::Cancelled => 0,
        };
        let observed = match kind {
            BudgetKind::Steps => self.steps.used(),
            BudgetKind::EmittedTokens => self.emitted_tokens,
            BudgetKind::HostCalls => self.host_calls,
            BudgetKind::HeapBytes => self.heap_peak,
            BudgetKind::Depth | BudgetKind::Expansions | BudgetKind::Cancelled => 0,
        };
        BudgetExhausted {
            kind,
            limit,
            observed,
        }
    }

    /// Returns whether the observed flag has requested cancellation.
    fn cancellation_requested(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

/// A shared handle to one chain's budget.
///
/// The chain outlives the machine that is currently spending it: a macro body
/// can expand another macro, and the nested run charges the same allowance. A
/// handle lets the interpreter, the kernel, and a nested expansion hold the
/// budget without each of them owning it. Every charge borrows the budget for
/// the duration of the call and releases it, so a nested run and the run that
/// started it never hold it at the same time.
///
/// Cloning the handle is cheap and every clone observes the same counters.
#[derive(Clone)]
pub struct BudgetHandle(Rc<RefCell<ChainBudget>>);

impl BudgetHandle {
    /// Wraps an owned budget.
    pub fn new(budget: ChainBudget) -> Self {
        Self(Rc::new(RefCell::new(budget)))
    }

    /// Runs `read` with a shared view of the budget.
    pub fn with<T>(&self, read: impl FnOnce(&ChainBudget) -> T) -> T {
        read(&self.0.borrow())
    }

    /// Runs `spend` with exclusive access to the budget.
    pub fn with_mut<T>(&self, spend: impl FnOnce(&mut ChainBudget) -> T) -> T {
        spend(&mut self.0.borrow_mut())
    }

    /// See [`ChainBudget::limits`].
    pub fn limits(&self) -> BudgetLimits {
        self.with(ChainBudget::limits)
    }

    /// See [`ChainBudget::refused`].
    pub fn refused(&self) -> Option<BudgetKind> {
        self.with(ChainBudget::refused)
    }

    /// See [`ChainBudget::observe_cancellation`].
    pub fn observe_cancellation(&self, flag: Arc<AtomicBool>) {
        self.with_mut(|budget| budget.observe_cancellation(flag));
    }

    /// See [`ChainBudget::charge_step`].
    pub fn charge_step(&self) -> Result<(), BudgetExhausted> {
        self.with_mut(ChainBudget::charge_step)
    }

    /// See [`ChainBudget::charge_steps`].
    pub fn charge_steps(&self, count: u64) -> Result<(), BudgetExhausted> {
        self.with_mut(|budget| budget.charge_steps(count))
    }

    /// See [`ChainBudget::refuse_steps`].
    pub fn refuse_steps(&self) -> BudgetExhausted {
        self.with_mut(ChainBudget::refuse_steps)
    }

    /// See [`ChainBudget::charge_tokens`].
    pub fn charge_tokens(&self, count: u64) -> Result<(), BudgetExhausted> {
        self.with_mut(|budget| budget.charge_tokens(count))
    }

    /// See [`ChainBudget::charge_host_call`].
    pub fn charge_host_call(&self) -> Result<(), BudgetExhausted> {
        self.with_mut(ChainBudget::charge_host_call)
    }

    /// See [`ChainBudget::charge_record`].
    pub fn charge_record(&self, charge: Charge) -> Result<(), BudgetExhausted> {
        self.with_mut(|budget| budget.charge_record(charge))
    }

    /// See [`ChainBudget::observe_heap`].
    pub fn observe_heap(&self, live: u64) -> Result<(), BudgetExhausted> {
        self.with_mut(|budget| budget.observe_heap(live))
    }

    /// See [`ChainBudget::steps_used`].
    pub fn steps_used(&self) -> u64 {
        self.with(ChainBudget::steps_used)
    }

    /// See [`ChainBudget::tokens_emitted`].
    pub fn tokens_emitted(&self) -> u64 {
        self.with(ChainBudget::tokens_emitted)
    }

    /// See [`ChainBudget::host_calls`].
    pub fn host_calls(&self) -> u64 {
        self.with(ChainBudget::host_calls)
    }

    /// See [`ChainBudget::heap_peak`].
    pub fn heap_peak(&self) -> u64 {
        self.with(ChainBudget::heap_peak)
    }
}
