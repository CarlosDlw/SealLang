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
//! - **Bounded.** Steps and call depth are checked before the work, and their
//!   limits are language constants ([`Limits`]). A runaway macro becomes a
//!   diagnostic, not a hang.
//! - **Total.** Every failure is a [`VmError`]: a panic carries the program's
//!   message, a fault names the invariant that broke, and a limit names the
//!   budget. The interpreter never unwinds and never aborts.
//! - **Structural.** A place is a path into a typed value, not a byte range, so an
//!   out-of-range access is a fault rather than memory corruption.
//!
//! # Scope
//!
//! This slice runs scalar and aggregate code: constants, arithmetic, casts,
//! comparisons, tuples, arrays, structs, enums, unions, references to whole
//! locals, direct calls, and recursion. Heap objects, destructors, slices,
//! string views, intrinsic methods, closure calls, and dynamic dispatch are
//! reported as [`VmError::Unsupported`] rather than skipped; later slices add
//! them, and a program that reaches one gets a diagnostic with the frames that
//! led to it.
//!
//! # Example
//!
//! ```ignore
//! let vm = seal_vm::Vm::new(&hir, &mir, &interner, 64);
//! let value = vm.run(definition, &[argument])?;
//! ```

#![warn(missing_docs)]

mod address;
mod allocator;
mod drop;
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
mod store;
mod trace;
mod typeinfo;
mod view;

#[cfg(test)]
mod tests;

pub use allocator::AllocatorSymbol;
pub use error::{Backtrace, BudgetView, FaultKind, FrameInfo, PanicReport, VmError};
pub use heap::{HeapFault, HeapPointer, HeapStats, Pointee, VmHeap};
pub use limits::Limits;
pub use trace::{Trace, TraceEvent};

use seal_def::DefId;
use seal_hir::Hir;
use seal_interp::ConstValue;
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
    hir: &'a Hir,
    mir: &'a seal_mir::Mir,
    interner: &'a Interner,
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
        Self {
            hir,
            mir,
            interner,
            pointer_width,
        }
    }

    /// Calls `def` with `args` under the default limits and returns its value.
    pub fn run(&self, def: DefId, args: &[ConstValue]) -> Result<ConstValue, VmError> {
        self.run_with(def, args, Limits::default())
            .map(|outcome| outcome.value)
    }

    /// Calls `def` with `args` and returns the value with the budget it used.
    pub fn run_with(
        &self,
        def: DefId,
        args: &[ConstValue],
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine(limits, span, false);
        let value = machine.run(self.instance(def), args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget(),
            heap: machine.heap_stats(),
        })
    }

    /// Calls `def` with `args` and returns the value, the budget, and the trace.
    pub fn run_traced(
        &self,
        def: DefId,
        args: &[ConstValue],
        limits: Limits,
    ) -> Result<TracedOutcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine(limits, span, true);
        let value = machine.run(self.instance(def), args, span)?;
        Ok(TracedOutcome {
            value,
            budget: machine.budget(),
            heap: machine.heap_stats(),
            trace: machine.trace(),
        })
    }

    /// Returns a run of `instance` with `args`, for callers that already have one.
    pub fn run_instance(
        &self,
        instance: Instance,
        args: &[ConstValue],
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let span = self.hir.definitions().get(instance.def).span;
        let mut machine = self.machine(limits, span, false);
        let value = machine.run(instance, args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget(),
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
        limits: Limits,
        host: &mut dyn seal_supermacro::Host,
    ) -> Result<Outcome, VmError> {
        let span = self.entry_span(def);
        let mut machine = self.machine_with_host(limits, span, false, Some(host));
        let value = machine.run(self.instance(def), args, span)?;
        Ok(Outcome {
            value,
            budget: machine.budget(),
            heap: machine.heap_stats(),
        })
    }

    fn machine(&self, limits: Limits, entry_span: seal_span::Span, trace: bool) -> Machine<'_> {
        self.machine_with_host(limits, entry_span, trace, None)
    }

    fn machine_with_host<'h>(
        &'h self,
        limits: Limits,
        entry_span: seal_span::Span,
        trace: bool,
        host: Option<&'h mut dyn seal_supermacro::Host>,
    ) -> Machine<'h> {
        let mut setup = interp::Setup::new(limits, entry_span, trace);
        setup.host = host;
        Machine::new(self.hir, self.mir, self.interner, self.pointer_width, setup)
    }

    fn instance(&self, def: DefId) -> Instance {
        Instance::new(def, self.hir.ty_ctxt().empty_substs())
    }

    fn entry_span(&self, def: DefId) -> seal_span::Span {
        self.hir.definitions().get(def).span
    }
}
