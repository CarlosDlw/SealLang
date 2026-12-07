//! The budget one invocation chain may spend.
//!
//! A macro runs inside the compiler, so every resource it touches needs a bound
//! that belongs to the *chain* rather than to a single invocation: a macro that
//! calls another macro must not get a fresh allowance at every level, or a
//! recursive shape with a changing input would terminate only by exhausting the
//! machine. One [`ChainBudget`] is therefore created where a chain starts and
//! passed down by reference.
//!
//! Steps come from the shared core's [`StepCounter`] — the same counter
//! constant evaluation uses — so both engines charge by the same rule even
//! though they loop over different units. The remaining counters are written
//! here, and each one saturates: a budget that has reached its limit keeps
//! refusing instead of wrapping back to zero.

use std::cell::RefCell;
use std::rc::Rc;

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
        }
    }
}

/// The bounds of one chain.
///
/// The values are the design's: a million emitted tokens, a chain of 128
/// invocations, and ten million steps, which is the same step limit constant
/// evaluation uses. A caller that needs different bounds builds them, because a
/// budget is a value and never a global.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetLimits {
    /// Maximum number of executed steps.
    pub steps: u64,
    /// Maximum number of tokens emitted by the chain.
    pub emitted_tokens: u64,
    /// Maximum number of host operations dispatched.
    pub host_calls: u64,
    /// Maximum number of bytes the chain makes the compiler hold.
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

    /// The default number of bytes one chain may make the compiler hold.
    pub const DEFAULT_HEAP: u64 = 64 * 1024 * 1024;

    /// The number of invocations one chain may run.
    pub const DEFAULT_EXPANSIONS: u32 = 10_000;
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
}

/// A cost another invocation already paid, replayed on a cache hit.
///
/// A hit does not execute the macro again, but the chain is charged as if it
/// had: the counters a caller observes must not depend on whether the query
/// database had the value. The invocation that observes the hit is entered once
/// by the caller, so `expansions` is the number of *nested* invocations the
/// recorded run entered.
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
    heap_bytes: u64,
    depth: u32,
    expansions: u32,
    refused: Option<BudgetKind>,
}

impl ChainBudget {
    /// Creates a budget with `limits` and nothing spent.
    pub fn new(limits: BudgetLimits) -> Self {
        Self {
            limits,
            steps: StepCounter::new(limits.steps),
            emitted_tokens: 0,
            host_calls: 0,
            heap_bytes: 0,
            depth: 0,
            expansions: 0,
            refused: None,
        }
    }

    /// Replaces the bounds before the chain has charged any work.
    ///
    /// The declaration that opens a chain sets its allowance; once a step or an
    /// expansion is charged, changing the limits would make the counters
    /// ambiguous, so the call is refused.
    pub fn retune(&mut self, limits: BudgetLimits) -> bool {
        if self.steps_used() != 0
            || self.tokens_emitted() != 0
            || self.host_calls() != 0
            || self.heap_charged() != 0
            || self.expansions() != 0
        {
            return false;
        }
        self.limits = limits;
        self.steps = StepCounter::new(limits.steps);
        self.refused = None;
        true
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
    pub const fn refused(&self) -> Option<BudgetKind> {
        self.refused
    }

    /// Charges one executed step.
    pub fn charge_step(&mut self) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::Steps) {
            return Err(refused);
        }
        if !self.steps.charge() {
            return Err(self.refuse(BudgetKind::Steps));
        }
        Ok(())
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
    /// because replaying a million steps must not cost a million calls.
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
        self.expansions = self.expansions.saturating_add(charge.expansions);
        if self.expansions > self.limits.expansions {
            return Err(self.refuse(BudgetKind::Expansions));
        }
        Ok(())
    }

    /// Charges `bytes` of heap the chain keeps alive.
    ///
    /// The charge is cumulative rather than peak: a macro that allocates a
    /// hundred streams of a megabyte each has spent a hundred megabytes of the
    /// compiler's memory even if it dropped every one of them.
    pub fn charge_heap(&mut self, bytes: u64) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::HeapBytes) {
            return Err(refused);
        }
        self.heap_bytes = self.heap_bytes.saturating_add(bytes);
        if self.heap_bytes > self.limits.heap_bytes {
            return Err(self.refuse(BudgetKind::HeapBytes));
        }
        Ok(())
    }

    /// Opens one invocation, charging it against depth and expansions.
    ///
    /// The two counters are separate because they answer different questions:
    /// depth bounds the stack a nested chain may build, expansions bound the
    /// total work a wide chain may do.
    pub fn enter(&mut self) -> Result<(), BudgetExhausted> {
        if let Some(refused) = self.already_refused(BudgetKind::Depth) {
            return Err(refused);
        }
        if self.depth >= self.limits.depth {
            return Err(self.refuse(BudgetKind::Depth));
        }
        if self.expansions >= self.limits.expansions {
            return Err(self.refuse(BudgetKind::Expansions));
        }
        self.depth += 1;
        self.expansions = self.expansions.saturating_add(1);
        Ok(())
    }

    /// Closes the invocation [`ChainBudget::enter`] opened.
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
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

    /// Returns how many bytes the chain has charged.
    pub const fn heap_charged(&self) -> u64 {
        self.heap_bytes
    }

    /// Returns how many invocations are open.
    pub const fn depth(&self) -> u32 {
        self.depth
    }

    /// Returns how many invocations the chain has run.
    pub const fn expansions(&self) -> u32 {
        self.expansions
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
        let exceeded = match kind {
            BudgetKind::Steps => self.steps.is_exhausted(),
            BudgetKind::EmittedTokens => self.emitted_tokens > self.limits.emitted_tokens,
            BudgetKind::HostCalls => self.host_calls > self.limits.host_calls,
            BudgetKind::HeapBytes => self.heap_bytes > self.limits.heap_bytes,
            BudgetKind::Depth | BudgetKind::Expansions => false,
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
        };
        BudgetExhausted { kind, limit }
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

    /// See [`ChainBudget::retune`].
    pub fn retune(&self, limits: BudgetLimits) -> bool {
        self.with_mut(|budget| budget.retune(limits))
    }

    /// See [`ChainBudget::limits`].
    pub fn limits(&self) -> BudgetLimits {
        self.with(ChainBudget::limits)
    }

    /// See [`ChainBudget::refused`].
    pub fn refused(&self) -> Option<BudgetKind> {
        self.with(ChainBudget::refused)
    }

    /// See [`ChainBudget::charge_step`].
    pub fn charge_step(&self) -> Result<(), BudgetExhausted> {
        self.with_mut(ChainBudget::charge_step)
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

    /// See [`ChainBudget::charge_heap`].
    pub fn charge_heap(&self, bytes: u64) -> Result<(), BudgetExhausted> {
        self.with_mut(|budget| budget.charge_heap(bytes))
    }

    /// See [`ChainBudget::enter`].
    pub fn enter(&self) -> Result<(), BudgetExhausted> {
        self.with_mut(ChainBudget::enter)
    }

    /// See [`ChainBudget::leave`].
    pub fn leave(&self) {
        self.with_mut(ChainBudget::leave)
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

    /// See [`ChainBudget::heap_charged`].
    pub fn heap_charged(&self) -> u64 {
        self.with(ChainBudget::heap_charged)
    }

    /// See [`ChainBudget::depth`].
    pub fn depth(&self) -> u32 {
        self.with(ChainBudget::depth)
    }

    /// See [`ChainBudget::expansions`].
    pub fn expansions(&self) -> u32 {
        self.with(ChainBudget::expansions)
    }
}
