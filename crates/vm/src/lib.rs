//! A deterministic interpreter for Seal MIR.
//!
//! A supermacro is an ordinary function, so the compiler runs it the way the
//! language says functions run: as MIR, in this interpreter, over the same values
//! constant evaluation produces. Nothing here is specific to macros, which is the
//! point — a macro uses the language, not a subset invented for it.
//!
//! # Contract
//!
//! - **Deterministic.** No clock, no random source, no address, no hash
//!   iteration. Two runs of one program produce the same value, the same step
//!   count, and the same trace.
//! - **Bounded.** Steps and host calls are charged to the invocation chain's
//!   [`ChainBudget`], so a nested run spends from the same allowance as its
//!   caller. The machine's own bounds — frame depth and arena bytes — are
//!   [`Limits`]. Every bound is checked before the work, so a runaway macro
//!   becomes a diagnostic, not a hang.
//! - **Total.** Every failure is a [`VmError`]: a panic carries the program's
//!   message, a fault names the invariant that broke, and a limit names the
//!   budget. The interpreter never unwinds and never aborts.
//! - **Structural.** A place is a path into a typed value, not a byte range, so an
//!   out-of-range access is a fault rather than memory corruption.
//!
//! # Scope
//!
//! The machine runs the language: scalars and their operators, aggregates,
//! references and raw pointers, slices and string views, heap objects over the
//! allocator symbols, destructors, closures, direct and indirect calls, and
//! dynamic dispatch. An operation it does not model is reported as
//! [`VmError::Unsupported`] rather than skipped, so a program that reaches one
//! gets a diagnostic with the frames that led to it.
//!
//! # Example
//!
//! ```ignore
//! let vm = seal_vm::Vm::new(&hir, &mir, &interner, 64);
//! let mut budget = ChainBudget::new(BudgetLimits::default());
//! let value = vm.run_with(definition, &[argument], &mut budget, Limits::default())?;
//! ```

#![warn(missing_docs)]

mod address;
mod allocator;
mod drop;
mod env;
mod equality;
mod error;
mod heap;
mod interp;
mod intrinsic;
mod limits;
mod memory;
mod ops;
mod place;
mod projection;
mod snapshot;
mod store;
mod trace;
mod typeinfo;
mod view;

#[cfg(test)]
mod tests;

pub use allocator::AllocatorSymbol;
pub use env::{DefinitionFacts, Env, Program};
pub use error::{Backtrace, BudgetView, FaultKind, FrameInfo, PanicReport, VmError};
pub use heap::{HeapFault, HeapPointer, HeapStats, Pointee, VmHeap};
pub use limits::Limits;
pub use snapshot::Snapshot;
pub use trace::{Trace, TraceEvent};

use seal_def::DefId;
use seal_hir::Hir;
use seal_interp::ConstValue;
use seal_supermacro::{BudgetHandle, BudgetLimits, ChainBudget};
use seal_symbol::Interner;
use seal_ty::Instance;

use interp::Machine;

/// The result of a run that produced a value.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    /// The value the entry function returned.
    pub value: ConstValue,
    /// How much of the chain's budget the run used.
    pub budget: BudgetView,
    /// What the run did with the heap.
    pub heap: HeapStats,
}

/// The result of a traced run.
#[derive(Clone, Debug, PartialEq)]
pub struct TracedOutcome {
    /// The value the entry function returned.
    pub value: ConstValue,
    /// How much of the chain's budget the run used.
    pub budget: BudgetView,
    /// What the run did with the heap.
    pub heap: HeapStats,
    /// The blocks the run entered, in execution order.
    pub trace: Trace,
}

/// A deterministic MIR interpreter.
///
/// One `Vm` is a view over already-lowered MIR; a run keeps its own counter,
/// store, and frames, so two runs cannot share a budget by accident.
pub struct Vm<'a> {
    /// The program this interpreter reads.
    ///
    /// Boxed so the two ways to build one — the live front end and a frozen
    /// snapshot — share one type: a caller that adds a run over a batch does not
    /// change the signature of every entry point here. The allocation happens
    /// once per `Vm`, not once per run.
    env: Box<dyn Env + 'a>,
    pointer_width: u8,
}

impl<'a> Vm<'a> {
    /// Creates an interpreter over one file's HIR and MIR.
    pub fn new(
        hir: &'a Hir,
        mir: &'a seal_mir::Mir,
        interner: &'a Interner,
        pointer_width: u8,
    ) -> Self {
        Self::over(Program::new(hir, mir, interner), pointer_width)
    }

    /// Creates an interpreter over a frozen program.
    ///
    /// A run over a snapshot reads the same tables a live run does, copied once
    /// by the caller, so a batch of runs can share it across threads.
    pub fn over_snapshot(snapshot: &'a Snapshot, pointer_width: u8) -> Self {
        Self::over(snapshot, pointer_width)
    }

    /// Creates an interpreter over any program view.
    pub fn over(env: impl Env + 'a, pointer_width: u8) -> Self {
        Self {
            env: Box::new(env),
            pointer_width,
        }
    }

    /// Calls `def` with `args` under a fresh default budget and returns its value.
    ///
    /// This is a run that starts the chain: a caller that already owns a chain
    /// passes it to [`Vm::run_with`] instead, so a nested call spends from the
    /// same allowance as the invocation that made it.
    pub fn run(&self, def: DefId, args: &[ConstValue]) -> Result<ConstValue, VmError> {
        let budget = ChainBudget::new(BudgetLimits::default()).shared();
        self.run_with(def, args, &budget, Limits::default())
            .map(|outcome| outcome.value)
    }

    /// Calls `def` with `args`, charging `budget` and returning the value.
    pub fn run_with(
        &self,
        def: DefId,
        args: &[ConstValue],
        budget: &BudgetHandle,
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine(limits, budget, span, false);
        let value = machine.run(self.instance(def), args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget_view(),
            heap: machine.heap_stats(),
        })
    }

    /// Calls `def` with `args` and returns the value, the budget, and the trace.
    pub fn run_traced(
        &self,
        def: DefId,
        args: &[ConstValue],
        budget: &BudgetHandle,
        limits: Limits,
    ) -> Result<TracedOutcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine(limits, budget, span, true);
        let value = machine.run(self.instance(def), args, span)?;
        Ok(TracedOutcome {
            value,
            budget: machine.budget_view(),
            heap: machine.heap_stats(),
            trace: machine.trace(),
        })
    }

    /// Returns a run of `instance` with `args`, for callers that already have one.
    pub fn run_instance(
        &self,
        instance: Instance,
        args: &[ConstValue],
        budget: &BudgetHandle,
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(instance.def);
        let mut machine = self.machine(limits, budget, span, false);
        let value = machine.run(instance, args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget_view(),
            heap: machine.heap_stats(),
        })
    }

    /// Calls `def` with `args` and dispatches host operations into `host`.
    ///
    /// A run with a host is how a macro body executes: the operations it calls are
    /// the only way it can reach the compiler, so the host is what gives the run
    /// an effect beyond its return value.
    pub fn run_with_host(
        &self,
        def: DefId,
        args: &[ConstValue],
        budget: &BudgetHandle,
        limits: Limits,
        host: &mut dyn seal_supermacro::Host,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine_with_host(limits, budget, span, false, Some(host));
        let value = machine.run(self.instance(def), args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget_view(),
            heap: machine.heap_stats(),
        })
    }

    /// Calls `instance` with `args` and dispatches host operations into `host`.
    ///
    /// The compiler builds a value before a macro body runs — the parameter
    /// parsed from the invocation — by running a definition it did not start
    /// from. The body is in the same table as the macro's own, and the run
    /// spends the invocation's budget, so a nested call cannot escape the
    /// chain it belongs to.
    pub fn run_instance_with_host(
        &self,
        instance: Instance,
        args: &[ConstValue],
        budget: &BudgetHandle,
        limits: Limits,
        host: &mut dyn seal_supermacro::Host,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(instance.def);
        let mut machine = self.machine_with_host(limits, budget, span, false, Some(host));
        let value = machine.run(instance, args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget_view(),
            heap: machine.heap_stats(),
        })
    }

    fn machine<'h>(
        &'h self,
        limits: Limits,
        budget: &'h BudgetHandle,
        entry_span: seal_span::Span,
        trace: bool,
    ) -> Machine<'h> {
        self.machine_with_host(limits, budget, entry_span, trace, None)
    }

    fn machine_with_host<'h>(
        &'h self,
        limits: Limits,
        budget: &'h BudgetHandle,
        entry_span: seal_span::Span,
        trace: bool,
        host: Option<&'h mut dyn seal_supermacro::Host>,
    ) -> Machine<'h> {
        let mut setup = interp::Setup::new(limits, budget, entry_span, trace);
        setup.host = host;
        Machine::new(self.env.as_ref(), self.pointer_width, setup)
    }

    fn instance(&self, def: DefId) -> Instance {
        Instance::new(def, self.env.types().empty_substs())
    }

    fn entry_span(&self, def: DefId) -> seal_span::Span {
        self.env.definition(def).span
    }
}
