//! The identity and the bounded work of one expansion chain.
//!
//! A chain is not "one package" and not "one run": it starts at a top-level
//! invocation and every expansion that invocation asks for, directly or through
//! another macro body, belongs to it. The chain is a value because three things
//! need it at once: the runtime pushes and pops its frames, the driver names it
//! in a refusal, and the report counts what it did.
//!
//! The two limits owned here are the ones a stack can answer. [`ChainHandle`]
//! refuses a frame that would open more than [`BudgetLimits::depth`] invocations
//! and a chain that would run more than [`BudgetLimits::expansions`] of them.
//! Both checks happen before the frame is pushed and before any host call, so a
//! refused invocation never appears in the path and never costs work the
//! diagnostic cannot describe. The step, token, host-call, and heap counters live
//! in [`crate::ChainBudget`], because they are spent by a run rather than by the
//! stack.
//!
//! The handle is `Arc<Mutex<..>>` rather than `Rc<RefCell<..>>` on purpose:
//! expansion is serial today, so the mutex is uncontended, but the chain is the
//! value a future worker pool would share, and choosing the thread-safe shape
//! now keeps that growth from changing the chain's identity or its limits.
//!
//! Ids come from a process-wide monotonic counter. They are never reused, which
//! is the property a tool needs to tell two chains of one build apart; the
//! counter is not part of any output, so a build's bytes do not depend on it.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use seal_def::DefId;
use seal_hash::Fingerprint;

use crate::budget::{BudgetExhausted, BudgetKind, BudgetLimits};

/// The next chain number handed out in this process.
static NEXT_CHAIN: AtomicU64 = AtomicU64::new(0);

/// The opaque identity of one expansion chain.
///
/// Two chains never share an id, including chains of different sessions in one
/// process. The value is not printed in a build artifact: it exists so a
/// diagnostic, a counter, or a future worker can name the chain it means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChainId(u64);

impl ChainId {
    /// Builds the id with the given sequence number.
    ///
    /// The constructor exists for tests that need a stable value; a chain built
    /// by [`ChainHandle::new`] takes the next number from the process counter.
    pub const fn from_sequence(sequence: u64) -> Self {
        Self(sequence)
    }

    /// Returns the sequence number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Takes the next number in this process.
    fn next() -> Self {
        Self(NEXT_CHAIN.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for ChainId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{}", self.0)
    }
}

/// One invocation on a chain.
///
/// The definition and the argument fingerprint are the pair a repeated call is
/// compared with: the same definition with a different input is ordinary
/// recursion, and the same definition with the same input can never terminate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainFrame {
    /// The definition the frame runs.
    pub definition: DefId,
    /// The name the diagnostics spell it with.
    pub name: String,
    /// The fingerprint of the arguments the frame received.
    pub arguments: Fingerprint,
}

/// The frames of a chain, outermost first.
///
/// The path is a snapshot: changing the chain afterwards does not change a value
/// already handed to a diagnostic or a report. It renders `a -> b -> c`, which is
/// the same spelling the front end uses for an expansion cycle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChainPath {
    frames: Vec<ChainFrame>,
}

impl ChainPath {
    /// Returns the frames, outermost first.
    pub fn frames(&self) -> &[ChainFrame] {
        &self.frames
    }

    /// Returns whether the path names no frame.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Returns the macro names, outermost first.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.frames.iter().map(|frame| frame.name.as_str())
    }
}

impl fmt::Display for ChainPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names = self.names();
        if let Some(first) = names.next() {
            formatter.write_str(first)?;
            for name in names {
                write!(formatter, " -> {name}")?;
            }
        }
        Ok(())
    }
}

/// The mutable state one chain shares.
#[derive(Debug)]
struct ChainState {
    id: ChainId,
    limits: BudgetLimits,
    frames: Vec<ChainFrame>,
    expansions: u32,
    /// The first limit this chain refused, so the driver reports it once.
    refused: Option<BudgetKind>,
}

impl ChainState {
    /// Returns why a frame cannot be pushed, if it cannot.
    fn exhaustion(&self, kind: BudgetKind) -> BudgetExhausted {
        let limit = match kind {
            BudgetKind::Depth => u64::from(self.limits.depth),
            BudgetKind::Expansions => u64::from(self.limits.expansions),
            _ => 0,
        };
        let observed = match kind {
            BudgetKind::Depth => self.frames.len() as u64,
            BudgetKind::Expansions => u64::from(self.expansions),
            _ => 0,
        };
        BudgetExhausted {
            kind,
            limit,
            observed,
        }
    }

    /// Remembers the first refusal and returns it.
    fn refuse(&mut self, kind: BudgetKind) -> BudgetExhausted {
        self.refused.get_or_insert(kind);
        self.exhaustion(kind)
    }
}

/// A shared handle to one expansion chain.
///
/// Cloning the handle is cheap and every clone sees the same frames and counters.
/// The handle is the chain: the runtime that runs nested invocations, the driver
/// that reports a refusal, and the report that counts the depth all hold the same
/// value.
#[derive(Clone, Debug)]
pub struct ChainHandle(Arc<Mutex<ChainState>>);

impl ChainHandle {
    /// Creates a chain that enforces `limits`.
    ///
    /// The limits are fixed for the chain's whole life. There is no retune: a
    /// nested declaration cannot raise the allowance of the invocation that
    /// reached it, and a later call cannot change a limit the earlier calls
    /// already counted against.
    pub fn new(limits: BudgetLimits) -> Self {
        Self(Arc::new(Mutex::new(ChainState {
            id: ChainId::next(),
            limits,
            frames: Vec::new(),
            expansions: 0,
            refused: None,
        })))
    }

    /// Returns the chain's identity.
    pub fn id(&self) -> ChainId {
        self.lock().id
    }

    /// Returns the limits the chain enforces.
    pub fn limits(&self) -> BudgetLimits {
        self.lock().limits
    }

    /// Returns how many invocations are open.
    pub fn depth(&self) -> u32 {
        self.lock().frames.len().try_into().unwrap_or(u32::MAX)
    }

    /// Returns how many invocations the chain has run, the top-level one included.
    pub fn expansions(&self) -> u32 {
        self.lock().expansions
    }

    /// Returns the frames currently open, outermost first.
    pub fn path(&self) -> ChainPath {
        ChainPath {
            frames: self.lock().frames.clone(),
        }
    }

    /// Opens one invocation.
    ///
    /// A frame that repeats an open invocation with the same input is a cycle,
    /// not a limit: the path it would never leave is reported and nothing is
    /// pushed. A frame that would exceed the depth or the expansion count is
    /// refused before the push, so the path always describes work that ran.
    ///
    /// The returned guard pops the frame on every path out of the invocation,
    /// including an error or a panic.
    pub fn enter(
        &self,
        definition: DefId,
        name: &str,
        arguments: Fingerprint,
    ) -> Result<ChainEnter, ChainEnterError> {
        let mut state = self.lock();
        let frame = ChainFrame {
            definition,
            name: name.to_owned(),
            arguments,
        };
        if let Some(position) = state
            .frames
            .iter()
            .position(|open| open.definition == definition && open.arguments == arguments)
        {
            let mut frames = state.frames[position..].to_vec();
            frames.push(frame);
            return Err(ChainEnterError::Cycle(ChainPath { frames }));
        }
        if let Some(kind) = state.refused {
            return Err(ChainEnterError::Budget(state.exhaustion(kind)));
        }
        if state.frames.len() as u64 >= u64::from(state.limits.depth) {
            return Err(ChainEnterError::Budget(state.refuse(BudgetKind::Depth)));
        }
        if state.expansions >= state.limits.expansions {
            return Err(ChainEnterError::Budget(
                state.refuse(BudgetKind::Expansions),
            ));
        }
        state.frames.push(frame);
        state.expansions = state.expansions.saturating_add(1);
        drop(state);
        Ok(ChainEnter {
            chain: self.clone(),
        })
    }

    /// Charges `count` invocations a recorded run entered.
    ///
    /// A cache hit does not execute the nested calls, but the chain is charged
    /// as if it had: the counters a caller observes must not depend on whether
    /// the query database held the value. The invocation that observed the hit
    /// was already counted by [`ChainHandle::enter`], so the caller charges the
    /// recorded count minus one.
    pub fn charge_expansions(&self, count: u32) -> Result<(), BudgetExhausted> {
        let mut state = self.lock();
        if let Some(kind) = state.refused {
            return Err(state.exhaustion(kind));
        }
        state.expansions = state.expansions.saturating_add(count);
        if state.expansions > state.limits.expansions {
            return Err(state.refuse(BudgetKind::Expansions));
        }
        Ok(())
    }

    /// Pops the frame the matching [`ChainEnter`] pushed.
    fn leave(&self) {
        let mut state = self.lock();
        // A guard only exists for a push that succeeded, but a defensively empty
        // stack is cheaper than trusting a pairing across every error path.
        state.frames.pop();
    }

    /// Locks the state, recovering from a panic in another holder.
    ///
    /// A poisoned chain is one whose frame bookkeeping may be half-done; the
    /// process is already unwinding, and recovering the lock lets the report of
    /// the original panic run instead of turning it into a second panic.
    fn lock(&self) -> MutexGuard<'_, ChainState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A frame that leaves the chain when it is dropped.
pub struct ChainEnter {
    chain: ChainHandle,
}

impl fmt::Debug for ChainEnter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChainEnter")
            .field("id", &self.chain.id())
            .field("depth", &self.chain.depth())
            .finish()
    }
}

impl Drop for ChainEnter {
    fn drop(&mut self) {
        self.chain.leave();
    }
}

/// Why a frame could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainEnterError {
    /// The invocation repeats an open frame with the same input.
    ///
    /// The path is the cycle, outermost frame first and the repeated invocation
    /// last.
    Cycle(ChainPath),
    /// The chain has no room for the invocation.
    Budget(BudgetExhausted),
}
