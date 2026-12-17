//! The machine: frames, block walking, and rvalue evaluation.

use seal_def::DefId;
use seal_interp::{AllocId, ConstValue};
use seal_mir::{
    BasicBlockId, Body, CallTarget, Constant, DropKind, Operand, Rvalue, Statement, StatementKind,
    TerminatorKind,
};
use seal_span::Span;
use seal_supermacro::{BudgetExhausted, BudgetHandle, OpSpec, OpTable};
use seal_ty::{ConstRef, Instance, IntTy, TraitRef, TyId, TyKind, UintTy};

use crate::error::{Backtrace, BudgetView, FaultKind, FrameInfo, PanicReport, VmError};
use crate::limits::Limits;
use crate::ops::{self, OpError};
use crate::place::Resolved;
use crate::store::{Store, shape};
use crate::trace::{Trace, TraceEvent};

/// How many steps a machine runs before it settles them with the chain.
///
/// A quantum bounds what a cancellation waits for, and it is the only reason the
/// number is not infinite: the step limit is checked locally, block by block, so
/// a runaway body still stops exactly at its bound. No block costs a borrow of
/// the chain's budget inside a quantum, and the counters a host call or a report
/// reads are settled at the boundary.
const STEP_FLUSH_QUANTUM: u64 = 4096;

/// One active call.
pub(crate) struct Frame {
    /// The function this frame runs.
    pub(crate) def: DefId,
    /// One slot per body local, indexed by local.
    pub(crate) locals: Vec<AllocId>,
    /// The source range of the call that entered this frame.
    pub(crate) call_span: Option<Span>,
    /// The block this frame is executing.
    pub(crate) block: BasicBlockId,
    /// The source range of the operation this frame is executing.
    pub(crate) span: Span,
}

/// The interpreter for one expansion chain.
pub(crate) struct Machine<'a> {
    /// The program this run reads: the live front end or a frozen snapshot.
    pub(crate) env: &'a dyn crate::Env,
    pub(crate) pointer_width: u8,
    pub(crate) limits: Limits,
    /// The chain's allowance. Steps and host calls are charged here and nowhere
    /// else, so a nested run spends from the same counter its caller did. The
    /// handle is shared because a nested expansion runs while this machine is
    /// suspended inside a host call.
    pub(crate) budget: BudgetHandle,
    pub(crate) store: Store,
    pub(crate) frames: Vec<Frame>,
    /// The host the run dispatches into, when one was installed.
    ///
    /// A run without a host can execute ordinary code; a host operation is a
    /// boundary crossing, so a call in a run with no host is a fault rather than
    /// a silent success.
    pub(crate) host: Option<&'a mut dyn seal_supermacro::Host>,
    /// The operation table entry each host declaration names, by definition
    /// index.
    ///
    /// A running body calls the same operations thousands of times, and the table
    /// is fixed for the build, so the lookup happens once per declaration per run
    /// and every call reads a slot.
    host_specs: Vec<Option<&'static OpSpec>>,
    /// The argument buffer host calls reuse, so a call allocates nothing.
    host_arguments: Vec<seal_supermacro::HostValue>,
    /// The steps this machine executed.
    ///
    /// The count is local: a block entry is an addition, and the chain is charged
    /// at the points where the count becomes observable. It matches the chain's
    /// own counter whenever the machine is between flushes, because nothing else
    /// spends steps outside a host call (a nested expansion flushes first).
    steps: u64,
    /// The steps executed since the last flush.
    pending_steps: u64,
    /// The chain's step limit, read once when the run started.
    step_limit: u64,
    trace: Option<Trace>,
    entry_span: Span,
}

/// What one run is configured with, besides the program.
///
/// The configuration travels as one value because every piece of it belongs to
/// the same decision: how much this run may spend, where it started, whether it
/// records a trace, and which host it dispatches into.
pub(crate) struct Setup<'h> {
    pub(crate) limits: Limits,
    pub(crate) budget: &'h BudgetHandle,
    pub(crate) entry_span: Span,
    pub(crate) trace: bool,
    pub(crate) host: Option<&'h mut dyn seal_supermacro::Host>,
}

impl<'h> Setup<'h> {
    /// Creates a run configuration with no host installed.
    pub(crate) fn new(
        limits: Limits,
        budget: &'h BudgetHandle,
        entry_span: Span,
        trace: bool,
    ) -> Self {
        Self {
            limits,
            budget,
            entry_span,
            trace,
            host: None,
        }
    }
}

impl<'a> Machine<'a> {
    /// Creates a machine for one run.
    pub(crate) fn new(env: &'a dyn crate::Env, pointer_width: u8, setup: Setup<'a>) -> Self {
        let Setup {
            limits,
            budget,
            entry_span,
            trace,
            host,
        } = setup;
        let step_limit = budget.limits().steps;
        let budget = budget.clone();
        Self {
            env,
            pointer_width,
            limits,
            budget,
            store: Store::new(limits.heap_bytes, pointer_width),
            frames: Vec::new(),
            host,
            host_specs: Vec::new(),
            host_arguments: Vec::new(),
            pending_steps: 0,
            steps: 0,
            step_limit,
            trace: trace.then(Trace::default),
            entry_span,
        }
    }

    /// Runs one instance with `args` and returns its value.
    pub(crate) fn run(
        &mut self,
        instance: Instance,
        args: &[ConstValue],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let result = self.call(instance, args, span);
        // The count this run reports is charged before anyone reads it. A run
        // that failed still reports the steps it ran, so its refusal settles them
        // too; the flush cannot replace the run's own error.
        let flushed = self.flush_steps(span);
        let value = result?;
        flushed?;
        self.finish_heap(span)?;
        Ok(value)
    }

    /// Counts one executed step.
    ///
    /// Every block the body walks is one step. The chain is charged in bulk at
    /// the points where the count becomes observable, so a block entry costs an
    /// addition instead of a borrow of the chain's budget and a cancellation
    /// load. The limit itself is checked here, against the copy the run read when
    /// it started, which is why the step that goes past the bound is refused
    /// exactly where it always was.
    fn charge_step(&mut self, span: Span) -> Result<(), VmError> {
        if self.steps >= self.step_limit {
            // Everything that ran is charged, then the refusal is recorded. The
            // step past the bound never ran, so it is never charged.
            self.flush_steps(span)?;
            let exhausted = self.budget.refuse_steps();
            return Err(self.step_error(exhausted, span));
        }
        self.steps += 1;
        self.pending_steps += 1;
        if self.pending_steps >= STEP_FLUSH_QUANTUM {
            self.flush_steps(span)?;
        }
        Ok(())
    }

    /// Charges the steps this machine ran since its last flush.
    ///
    /// A flush is also where cancellation is observed, so a watchdog that asks a
    /// long-running body to stop is answered within one quantum of steps.
    fn flush_steps(&mut self, span: Span) -> Result<(), VmError> {
        let pending = std::mem::take(&mut self.pending_steps);
        match self.budget.charge_steps(pending) {
            Ok(()) => Ok(()),
            Err(exhausted) => Err(self.step_error(exhausted, span)),
        }
    }

    /// Re-reads the chain's step count after a nested expansion spent from it.
    ///
    /// A nested run charges its own steps to the same chain, so the machine's
    /// copy is behind by exactly what the nested run spent. Reading it back after
    /// the host call keeps the local count equal to the chain's, which is what
    /// lets the limit be checked without touching the budget.
    fn resync_steps(&mut self) {
        self.steps = self.budget.steps_used();
    }

    /// Builds the error a refusal produces.
    fn step_error(&self, exhausted: BudgetExhausted, span: Span) -> VmError {
        VmError::StepLimit {
            limit: exhausted.limit,
            used: self.budget.steps_used(),
            backtrace: self.backtrace(span),
        }
    }

    /// Checks that the run released every heap region.
    ///
    /// A region still live when the entry function returned is an interpreter
    /// bug rather than a program error: the language's owning types release what
    /// they allocate, and the VM releases the rest when a frame is popped.
    fn finish_heap(&mut self, span: Span) -> Result<(), VmError> {
        // A literal's bytes are the run's static data. The program never asked
        // for them, so they are released before the leak check, which reports what
        // the program allocated.
        for cell in self.store.statics() {
            let Some(pointer) = self.store.heap_of(cell) else {
                continue;
            };
            let size = self.store.heap().size_of(pointer).unwrap_or(0);
            let _ = self.store.heap_mut().release(pointer, size);
        }
        self.store.clear_statics();
        let result = self.store.heap_mut().finish();
        match result {
            Ok(()) => Ok(()),
            Err(fault) => Err(self.fault(FaultKind::Heap(fault), span)),
        }
    }

    /// Returns what this run did with the heap.
    pub(crate) fn heap_stats(&self) -> crate::heap::HeapStats {
        self.store.heap_stats()
    }

    /// Returns what this run left of the chain's budget.
    ///
    /// The view is what a run reports; the chain's own counters stay the source
    /// of truth for every kind of charge, including the host calls this view
    /// does not repeat.
    pub(crate) fn budget_view(&self) -> BudgetView {
        BudgetView::new(
            self.budget.steps_used(),
            self.budget.limits().steps,
            self.limits.call_depth,
        )
    }

    /// Returns the execution trace, when one was requested.
    pub(crate) fn trace(&self) -> Trace {
        self.trace.clone().unwrap_or_default()
    }

    /// Returns the type kind of `ty`.
    pub(crate) fn kind(&self, ty: TyId) -> TyKind {
        self.env.types().kind(ty)
    }

    /// Builds a fault at `span`.
    pub(crate) fn fault(&self, kind: FaultKind, span: Span) -> VmError {
        VmError::Fault {
            kind,
            span,
            backtrace: self.backtrace(span),
        }
    }

    /// Builds an unsupported-operation error at `span`.
    pub(crate) fn unsupported(&self, operation: impl Into<String>, span: Span) -> VmError {
        VmError::Unsupported {
            operation: operation.into(),
            span,
            backtrace: self.backtrace(span),
        }
    }

    /// Builds a panic report at `span`.
    pub(crate) fn panic(&self, message: String, payload_ty: Option<TyId>, span: Span) -> VmError {
        VmError::Panic(PanicReport {
            message,
            payload_ty,
            span,
            backtrace: self.backtrace(span),
        })
    }

    fn backtrace(&self, span: Span) -> Backtrace {
        let mut frames: Vec<FrameInfo> = self
            .frames
            .iter()
            .rev()
            .map(|frame| FrameInfo {
                def: frame.def,
                call_span: frame.call_span,
                span: frame.span,
            })
            .collect();
        if let Some(innermost) = frames.first_mut() {
            innermost.span = span;
        }
        Backtrace::new(frames)
    }

    fn map_op_error(&self, error: OpError, span: Span) -> VmError {
        match error {
            OpError::DivisionByZero => {
                self.panic("attempt to divide by zero".to_owned(), None, span)
            }
            OpError::RemainderByZero => self.panic(
                "attempt to calculate the remainder with a divisor of zero".to_owned(),
                None,
                span,
            ),
            OpError::SignedOverflow => {
                self.panic("attempt to divide with overflow".to_owned(), None, span)
            }
            OpError::Unsupported(what) => self.unsupported(what, span),
            OpError::Shape { operation, found } => {
                self.fault(FaultKind::ValueShape { operation, found }, span)
            }
        }
    }

    /// Calls one instance and returns its value.
    pub(crate) fn call(
        &mut self,
        instance: Instance,
        args: &[ConstValue],
        call_span: Span,
    ) -> Result<ConstValue, VmError> {
        if self.frames.len() >= self.limits.call_depth {
            return Err(VmError::DepthLimit {
                limit: self.limits.call_depth,
                backtrace: self.backtrace(call_span),
            });
        }
        let body = self.body_for(instance, call_span)?;
        if args.len() != body.arg_count {
            return Err(self.fault(
                FaultKind::ArgumentCount {
                    expected: body.arg_count,
                    found: args.len(),
                },
                call_span,
            ));
        }
        let entry = body.entry;
        let mut locals = Vec::with_capacity(body.locals.len());
        for local in body.locals.iter() {
            locals.push(self.store.push(local.ty, None));
        }
        for (index, argument) in args.iter().enumerate() {
            let ty = body.locals[seal_mir::LocalId::from_u32(index as u32 + 1)
                .expect("an argument local is not the return place")]
            .ty;
            if !self.accepts(ty, argument) {
                return Err(self.fault(
                    FaultKind::ArgumentType {
                        expected: ty,
                        found: shape(argument),
                    },
                    call_span,
                ));
            }
            let slot = locals[index + 1];
            self.store
                .write(slot, argument.clone())
                .map_err(|kind| self.fault(kind, call_span))?;
        }
        if let Some(caller) = self.frames.last_mut() {
            caller.span = call_span;
        }
        let frame_index = self.frames.len();
        self.frames.push(Frame {
            def: instance.def,
            locals,
            call_span: (frame_index > 0).then_some(call_span),
            block: entry,
            span: call_span,
        });
        let result = self.execute(&body);
        let frame = self.frames.pop().expect("the frame was just pushed");
        self.release_promoted(&frame);
        result
    }

    /// Releases the regions a frame's promoted locals live in.
    ///
    /// A local that something took a reference into moved its value into a heap
    /// region so the reference had an address. The borrow checker proved no such
    /// reference outlives the frame, so the region ends with it; the program never
    /// allocated it and cannot observe it being released.
    fn release_promoted(&mut self, frame: &Frame) {
        for local in &frame.locals {
            let Some(pointer) = self.store.heap_of(*local) else {
                continue;
            };
            // A local whose value already moved out of its region left the
            // region released, so the size lookup fails and there is nothing
            // left to release.
            if let Ok(size) = self.store.heap().size_of(pointer) {
                let _ = self.store.heap_mut().release(pointer, size);
            }
        }
    }

    /// Runs one host operation through the installed host.
    ///
    /// The budget is charged before the handler runs, so a call the chain cannot
    /// afford never reaches the compiler: the bound is a property of the program,
    /// not of how far the handler happened to get. Arguments are converted by the
    /// declared parameter types and the result by the declared return type, which
    /// is what makes the boundary typed in both directions.
    fn host_call(
        &mut self,
        def: DefId,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let Some(declaration) = self.env.host_function(def) else {
            return Err(self.fault(FaultKind::MissingBody, span));
        };
        let spec = self.host_spec(def, declaration.op, span)?;
        if let Err(exhausted) = self.budget.charge_host_call() {
            return Err(VmError::HostCallLimit {
                limit: exhausted.limit,
                used: self.budget.host_calls(),
                backtrace: self.backtrace(span),
            });
        }
        // The steps this machine took since it last charged the chain are charged
        // now: a host call is where the count becomes observable, because the
        // operation can read the budget and a nested expansion spends from it.
        self.flush_steps(span)?;
        // The argument buffer is the machine's, so a call reuses the one before
        // it instead of asking the allocator for a fresh vector per call.
        let mut values = std::mem::take(&mut self.host_arguments);
        values.clear();
        for (argument, ty) in args.iter().zip(&declaration.params) {
            let value = self.read_operand(argument, span)?;
            values.push(self.host_argument(value, *ty, span)?);
        }
        let Some(host) = self.host.take() else {
            return Err(self.fault(
                FaultKind::HostBoundary {
                    operation: spec.name.to_owned(),
                    detail: "a host operation called without a host installed".to_owned(),
                },
                span,
            ));
        };
        let result = host.call_spec(spec, &values, self.host_span(span));
        self.host = Some(host);
        self.host_arguments = values;
        self.resync_steps();
        let value = result.map_err(|error| self.host_failure(error, span))?;
        self.host_result(declaration.ret, value, span)
    }

    /// Returns the operation table entry a host declaration names.
    ///
    /// The entry is frozen for the build, so one lookup per definition per run is
    /// enough: the table is indexed by the definition that declared it, and a
    /// call reads that slot. A declaration the table does not know is reported at
    /// the call that reached it, because the two sides disagree about what the
    /// compiler implements.
    fn host_spec(
        &mut self,
        def: DefId,
        op: seal_symbol::Symbol,
        span: Span,
    ) -> Result<&'static OpSpec, VmError> {
        let index = def.index() as usize;
        if let Some(Some(spec)) = self.host_specs.get(index) {
            return Ok(spec);
        }
        let name = self.env.interner().resolve(op);
        let Some(spec) = OpTable::lookup(name) else {
            return Err(self.fault(
                FaultKind::HostBoundary {
                    operation: name.to_owned(),
                    detail: "an operation the compiler does not implement".to_owned(),
                },
                span,
            ));
        };
        if self.host_specs.len() <= index {
            self.host_specs.resize(index + 1, None);
        }
        self.host_specs[index] = Some(spec);
        Ok(spec)
    }

    /// Returns the span a host operation stamps on what it produces.
    ///
    /// The operation runs inside a helper of the standard library, so the span
    /// of its own call instruction is a library line. The expression that asked
    /// for the helper — the `quote!` splice or template in the macro body — is
    /// the span of the call that entered the helper, which is what a generated
    /// token carries: a diagnostic on the macro's output names the template,
    /// never `quote.sl`. A host operation called from the body itself has no
    /// intervening frame, so its own instruction span is the answer.
    fn host_span(&self, span: Span) -> Span {
        self.frames
            .last()
            .and_then(|frame| frame.call_span)
            .unwrap_or(span)
    }

    /// Converts one argument from a VM value to a host value.
    fn host_argument(
        &self,
        value: ConstValue,
        ty: TyId,
        span: Span,
    ) -> Result<seal_supermacro::HostValue, VmError> {
        // The declared parameter type is the contract, and the interpreter's own
        // notion of a valid inhabitant is what decides whether the call may cross:
        // a `*str` argument is a reference to `str`, which is a fat pointer in the
        // value tree, and only this check knows that.
        if !self.accepts(ty, &value) {
            return Err(self.fault(
                FaultKind::ArgumentType {
                    expected: ty,
                    found: shape(&value),
                },
                span,
            ));
        }
        match &value {
            // The declared parameter type decides how the integer crosses: a
            // handle word and a `usize` travel as one word, while a 128-bit
            // argument keeps its full value, which is what a scalar splice needs.
            ConstValue::Int { bits, .. } => match self.kind(ty) {
                TyKind::Int(IntTy::I128) => Ok(seal_supermacro::HostValue::Int(*bits as i128)),
                TyKind::Uint(UintTy::U128) => Ok(seal_supermacro::HostValue::UInt(*bits)),
                _ => Ok(seal_supermacro::HostValue::Usize(*bits as u64)),
            },
            ConstValue::Bool(value) => Ok(seal_supermacro::HostValue::Bool(*value)),
            ConstValue::Char(value) => Ok(seal_supermacro::HostValue::Char(*value)),
            // A string argument is the text its bytes name. A literal names
            // interned bytes, and a string the body built at run time names a
            // heap range, so both read through the same view a string method
            // uses instead of only the interned case crossing the boundary.
            ConstValue::Str { .. }
            | ConstValue::RawStr { .. }
            | ConstValue::RawStrData { .. }
            | ConstValue::Slice { .. }
            | ConstValue::RawSlice { .. } => self.host_text(&value, ty, span),
            other => Err(self.fault(
                FaultKind::ArgumentType {
                    expected: ty,
                    found: shape(other),
                },
                span,
            )),
        }
    }

    /// Converts a string argument to the text it names.
    ///
    /// The declared parameter type is what says the argument is text; a slice of
    /// another element type keeps the shape error.
    fn host_text(
        &self,
        value: &ConstValue,
        ty: TyId,
        span: Span,
    ) -> Result<seal_supermacro::HostValue, VmError> {
        let is_text = match self.kind(ty) {
            TyKind::Str => true,
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                matches!(self.kind(pointee), TyKind::Str)
            }
            _ => false,
        };
        if !is_text {
            return Err(self.fault(
                FaultKind::ArgumentType {
                    expected: ty,
                    found: shape(value),
                },
                span,
            ));
        }
        let text = self.text_of(value, span)?;
        let length = text.len();
        let bytes = self.text_bytes(&text, 0, length, span)?;
        Ok(seal_supermacro::HostValue::Text(
            String::from_utf8_lossy(&bytes).into_owned(),
        ))
    }

    /// Converts the host's result back into a VM value.
    fn host_result(
        &self,
        ret: Option<TyId>,
        value: seal_supermacro::HostValue,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let Some(ty) = ret else {
            return match value {
                // An operation that returns nothing is called for its effect, and
                // the effect is already in the host's tables.
                seal_supermacro::HostValue::Usize(_) => Ok(ConstValue::Unit),
                other => Err(self.fault(
                    FaultKind::ValueShape {
                        operation: "a host operation",
                        found: other.kind_name(),
                    },
                    span,
                )),
            };
        };
        let candidate = match value {
            seal_supermacro::HostValue::Usize(bits) => ConstValue::Int {
                bits: u128::from(bits),
                ty,
            },
            seal_supermacro::HostValue::Int(value) => ConstValue::Int {
                bits: value as u128,
                ty,
            },
            seal_supermacro::HostValue::UInt(value) => ConstValue::Int { bits: value, ty },
            seal_supermacro::HostValue::Bool(value) => ConstValue::Bool(value),
            seal_supermacro::HostValue::Char(value) => ConstValue::Char(value),
            seal_supermacro::HostValue::Text(text) => ConstValue::Str {
                value: self.env.interner().intern(&text),
                ty,
            },
        };
        if !self.accepts(ty, &candidate) {
            return Err(self.fault(
                FaultKind::ValueShape {
                    operation: "a host operation",
                    found: shape(&candidate),
                },
                span,
            ));
        }
        Ok(candidate)
    }

    /// Turns a boundary failure into the VM error that reports it.
    fn host_failure(&self, error: seal_supermacro::HostError, span: Span) -> VmError {
        let kind = match error {
            seal_supermacro::HostError::Stale { op } => FaultKind::StaleHandle {
                operation: op.to_owned(),
            },
            seal_supermacro::HostError::StaleContext { op } => FaultKind::StaleContext {
                operation: op.to_owned(),
            },
            seal_supermacro::HostError::ForeignJoin { op } => FaultKind::ForeignJoin {
                operation: op.to_owned(),
            },
            seal_supermacro::HostError::Denied { op, capability } => FaultKind::CapabilityDenied {
                operation: op.to_owned(),
                capability: capability.name().to_owned(),
            },
            seal_supermacro::HostError::Parse { span, message } => {
                FaultKind::ParseFailure { span, message }
            }
            other => FaultKind::HostBoundary {
                operation: other.operation().to_owned(),
                detail: other.to_string(),
            },
        };
        self.fault(kind, span)
    }

    /// Runs one allocator symbol the runtime provides.
    ///
    /// The table is closed: a declaration naming any other symbol is `E2308`, so a
    /// macro cannot reach the host by inventing a name. A failed allocation is a
    /// diagnostic (`E2322`) rather than a null the program would have to check:
    /// the heap budget is a language limit, and a program cannot recover from it.
    fn call_allocator(
        &mut self,
        def: DefId,
        parameters: usize,
        args: &[ConstValue],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        if args.len() != parameters {
            return Err(self.fault(
                FaultKind::ArgumentCount {
                    expected: parameters,
                    found: args.len(),
                },
                span,
            ));
        }
        let declaration = self
            .env
            .extern_function(def)
            .ok_or_else(|| self.fault(FaultKind::MissingBody, span))?;
        let name = self.env.interner().resolve(declaration.symbol).to_owned();
        let ret = declaration.ret;
        let Some(symbol) = crate::allocator::AllocatorSymbol::from_name(&name) else {
            return Err(self.fault(
                FaultKind::ForeignSymbol { symbol: name },
                declaration.symbol_span,
            ));
        };
        match symbol {
            crate::allocator::AllocatorSymbol::Alloc
            | crate::allocator::AllocatorSymbol::AllocZeroed => {
                let size = self.usize_arg(&args[0], span)?;
                let align = self.usize_arg(&args[1], span)?;
                let zeroed = matches!(symbol, crate::allocator::AllocatorSymbol::AllocZeroed);
                let result = if zeroed {
                    self.store.heap_mut().allocate_zeroed(size, align)
                } else {
                    self.store.heap_mut().allocate(size, align)
                };
                let pointer = match result {
                    Ok(pointer) => pointer,
                    Err(fault) => return Err(self.fault(FaultKind::Heap(fault), span)),
                };
                let ty = ret.map_or_else(|| self.env.types().unit_ty(), |ty| self.pointed_ty(ty));
                let cell = self.store.push_heap(pointer, ty);
                self.pointer_value(cell, 0, ret, span)
            }
            crate::allocator::AllocatorSymbol::Realloc => {
                let (cell, offset) = self.pointer_arg(&args[0], span)?;
                let old_size = self.usize_arg(&args[1], span)?;
                let align = self.usize_arg(&args[2], span)?;
                let new_size = self.usize_arg(&args[3], span)?;
                let base = self
                    .store
                    .heap_of(cell)
                    .ok_or_else(|| self.fault(FaultKind::NotAPointer, span))?;
                let pointer = base.offset_by(byte_delta(offset));
                let result = self
                    .store
                    .heap_mut()
                    .resize(pointer, old_size, new_size, align);
                let moved = match result {
                    Ok(pointer) => pointer,
                    Err(fault) => return Err(self.fault(FaultKind::Heap(fault), span)),
                };
                let ty = ret.map_or_else(|| self.env.types().unit_ty(), |ty| self.pointed_ty(ty));
                let cell = self.store.push_heap(moved, ty);
                self.pointer_value(cell, 0, ret, span)
            }
            crate::allocator::AllocatorSymbol::Dealloc => {
                let (cell, offset) = self.pointer_arg(&args[0], span)?;
                let size = self.usize_arg(&args[1], span)?;
                let _align = self.usize_arg(&args[2], span)?;
                let base = self
                    .store
                    .heap_of(cell)
                    .ok_or_else(|| self.fault(FaultKind::NotAPointer, span))?;
                let pointer = base.offset_by(byte_delta(offset));
                match self.store.heap_mut().release(pointer, size) {
                    Ok(()) => Ok(ConstValue::Unit),
                    Err(fault) => Err(self.fault(FaultKind::Heap(fault), span)),
                }
            }
        }
    }

    /// Returns the pointee type of a pointer type.
    fn pointed_ty(&self, ty: TyId) -> TyId {
        match self.kind(ty) {
            TyKind::RawPtr { pointee, .. } | TyKind::Ref { pointee, .. } => pointee,
            _ => ty,
        }
    }

    /// Returns the type a pointer value names, which the pointer stores.
    fn pointer_pointee(&self, value: &ConstValue, span: Span) -> Result<TyId, VmError> {
        match value {
            ConstValue::Ref { pointee, .. } | ConstValue::RawPtr { pointee, .. } => Ok(*pointee),
            _ => Err(self.fault(FaultKind::NotAPointer, span)),
        }
    }

    /// Builds the trait reference a trait-object pointer names.
    ///
    /// The pointer's pointee is the object type, and the concrete type the
    /// coercion erased is the `Self` the reference is resolved against.
    fn object_trait_ref(
        &self,
        pointer_ty: TyId,
        concrete: TyId,
        span: Span,
    ) -> Result<TraitRef, VmError> {
        let mut ty = pointer_ty;
        loop {
            match self.kind(ty) {
                TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => ty = pointee,
                TyKind::Dyn {
                    trait_def,
                    args,
                    bindings,
                    ..
                } => {
                    return Ok(TraitRef::new(trait_def, concrete, args).with_bindings(bindings));
                }
                _ => {
                    return Err(self.unsupported(
                        "trait-object coercion whose target is not a trait object",
                        span,
                    ));
                }
            }
        }
    }

    /// Performs a dynamic call on a trait object.
    ///
    /// The object carries the concrete type it erases, so the callee is selected
    /// by the same rule a static call uses: the unique implementation of the
    /// principal trait for that type. The selected method receives the object's
    /// data pointer, which is the concrete `*Self` the method was written for.
    fn dynamic_call(
        &mut self,
        method: DefId,
        object: ConstValue,
        args: &[ConstValue],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let ConstValue::Dyn {
            data,
            data_offset,
            concrete,
            trait_ref,
        } = object
        else {
            return Err(self.fault(
                FaultKind::ValueShape {
                    operation: "dynamic call",
                    found: shape(&object),
                },
                span,
            ));
        };
        let trait_arguments = self.env.types().substs_args(trait_ref.args);
        let instance = self.trait_instance(
            trait_ref.trait_def,
            concrete,
            &trait_arguments,
            &[],
            method,
            span,
        )?;
        // The object itself is the receiver, unchanged: it already names its data
        // and its concrete type, which is exactly what the method's `*Self`
        // parameter dereferences.
        let receiver = ConstValue::Dyn {
            data,
            data_offset,
            concrete,
            trait_ref,
        };
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(receiver);
        values.extend_from_slice(args);
        self.call(instance, &values, span)
    }

    /// Calls a trait method declaration whose receiver is not a trait object.
    ///
    /// The declaration is symbolic until the receiver's type selects an
    /// implementation, so the same rule a dynamic call uses resolves it: the
    /// instance arguments carry `Self` first, then the trait's own arguments,
    /// then the method's.
    fn call_trait_method(
        &mut self,
        instance: Instance,
        values: &[ConstValue],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let Some(trait_def) = self.env.definition(instance.def).parent else {
            return Err(
                self.unsupported("trait method declaration whose owner is not a trait", span)
            );
        };
        let arguments = self.env.types().substs_args(instance.args);
        let Some((seal_ty::GenericArg::Type(self_ty), rest)) = arguments.split_first() else {
            return Err(self.unsupported("trait method instantiated without `Self`", span));
        };
        // The trait's own arguments are its parameters other than `Self`, which is
        // already the first instance argument.
        let trait_parameters = self
            .env
            .trait_definition(trait_def)
            .map(|definition| {
                definition
                    .generics
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .count()
            })
            .unwrap_or(0);
        if rest.len() < trait_parameters {
            return Err(self.unsupported("trait method instantiation shorter than the trait", span));
        }
        let (trait_arguments, method_arguments) = rest.split_at(trait_parameters);
        let resolved = self.trait_instance(
            trait_def,
            *self_ty,
            trait_arguments,
            method_arguments,
            instance.def,
            span,
        )?;
        self.call(resolved, values, span)
    }

    /// Selects the body a trait method declaration runs for a concrete type.
    ///
    /// The implementation answers with its own function when it defines the
    /// method, and with the trait's default body when it inherits it. A method
    /// the trait declares without a body and no implementation defines cannot be
    /// called at all, so the selection fails instead of running nothing.
    fn trait_instance(
        &self,
        trait_def: DefId,
        concrete: TyId,
        trait_arguments: &[seal_ty::GenericArg],
        method_arguments: &[seal_ty::GenericArg],
        method: DefId,
        span: Span,
    ) -> Result<Instance, VmError> {
        // The vtable the object carries must belong to the trait that declares the
        // method. A mismatch is a value the program could not have built, so it is
        // refused instead of running a body with the wrong layout.
        if self.env.definition(method).parent != Some(trait_def) {
            return Err(self.fault(FaultKind::VtableMismatch { method }, span));
        }
        let name = self.env.definition(method).name;
        let selection = TraitRef::new(
            trait_def,
            concrete,
            self.env.types().generic_substs(trait_arguments),
        );
        let Some((implementation, impl_arguments)) = self.env.select_trait_impl(selection) else {
            return Err(self.fault(FaultKind::VtableMismatch { method }, span));
        };
        if let Some(function) = implementation.method(name) {
            let mut arguments = impl_arguments;
            arguments.extend_from_slice(method_arguments);
            return Ok(Instance::new(
                function,
                self.env.types().generic_substs(&arguments),
            ));
        }
        // The impl inherits the method, so the trait's own body runs with the
        // flattened arguments it was declared with: `[Self, trait args, method
        // args]`.
        let default = self.env.trait_method(trait_def, name);
        let Some(default) = default else {
            return Err(self.fault(FaultKind::VtableMismatch { method }, span));
        };
        if self.env.body_of(default).is_none() {
            return Err(self.fault(FaultKind::VtableMismatch { method }, span));
        }
        let mut arguments = Vec::with_capacity(trait_arguments.len() + method_arguments.len() + 1);
        arguments.push(seal_ty::GenericArg::Type(concrete));
        arguments.extend_from_slice(trait_arguments);
        arguments.extend_from_slice(method_arguments);
        Ok(Instance::new(
            default,
            self.env.types().generic_substs(&arguments),
        ))
    }

    /// Calls an instance reached through a code address.
    ///
    /// A function pointer may name a plain function or a closure whose
    /// environment is empty — that is the only closure a pointer can erase. The
    /// closure body still expects its environment, so the call supplies the empty
    /// one, which is what a trampoline does in generated code.
    fn call_indirect(
        &mut self,
        instance: Instance,
        args: Vec<ConstValue>,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let body = self.body_for(instance, span)?;
        if body.kind != seal_mir::BodyKind::Closure {
            return self.call(instance, &args, span);
        }
        let environment = self.empty_environment(&body, span)?;
        let mut call = Vec::with_capacity(args.len() + 1);
        call.push(environment);
        call.extend(args);
        self.call(instance, &call, span)
    }

    /// Builds the empty environment a captureless closure body expects.
    fn empty_environment(&mut self, body: &Body, span: Span) -> Result<ConstValue, VmError> {
        let receiver_ty = body
            .locals
            .get(seal_mir::LocalId::from_u32(1).expect("the first parameter"))
            .map(|declaration| declaration.ty)
            .ok_or_else(|| self.fault(FaultKind::MissingLocal { local: 1 }, span))?;
        let (kind, pointee) = match self.kind(receiver_ty) {
            TyKind::Ref { kind, pointee, .. } => (Some(kind), pointee),
            TyKind::Adt { .. } => (None, receiver_ty),
            _ => {
                return Err(self.unsupported(
                    "function pointer to a closure whose body takes no environment",
                    span,
                ));
            }
        };
        let TyKind::Adt { adt, args, .. } = self.kind(pointee) else {
            return Err(self.unsupported(
                "function pointer to a closure with a non-aggregate environment",
                span,
            ));
        };
        if !self.env.types().adt(adt).fields.is_empty() {
            return Err(self.unsupported(
                "function pointer to a closure that captures its environment",
                span,
            ));
        }
        let environment = ConstValue::Struct {
            adt: self.env.types().adt(adt).def,
            args,
            fields: Vec::new(),
        };
        match kind {
            Some(kind) => {
                let alloc = self.store.push(pointee, Some(environment));
                Ok(ConstValue::Ref {
                    target: alloc,
                    offset: 0,
                    pointee,
                    kind,
                })
            }
            None => Ok(environment),
        }
    }

    /// Returns the instance a function pointer value names.
    ///
    /// A pointer to a code cell is the only shape that can be called indirectly;
    /// anything else is a value the program could not have produced as a callee.
    fn code_instance(&self, value: &ConstValue, span: Span) -> Result<Instance, VmError> {
        match value {
            ConstValue::RawPtr { target, .. } => self
                .store
                .code_of(*target)
                .ok_or_else(|| self.fault(FaultKind::NotAPointer, span)),
            _ => Err(self.fault(FaultKind::NotAPointer, span)),
        }
    }

    /// Calls the closure a function-trait bound was instantiated with.
    ///
    /// The statement stays symbolic in the source body: the bound says what may
    /// be called, not what is. After the body is instantiated the self type names
    /// a concrete closure, and its lifted body runs on the ordinary call path with
    /// the receiver the lowering already produced.
    fn call_closure(
        &mut self,
        self_ty: TyId,
        args: &[ConstValue],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        // A bound instantiated with a function pointer takes the pointer by value
        // or by borrow, depending on the kind the lowering chose.
        if matches!(self.kind(self_ty), TyKind::FnPtr(_)) {
            let bound_by_value = args
                .first()
                .is_some_and(|value| matches!(value, ConstValue::RawPtr { .. }));
            let callee = match args.first() {
                Some(value) if bound_by_value => value.clone(),
                Some(value) => {
                    let (target, offset) = self.pointer_arg(value, span)?;
                    let pointee = self.pointer_pointee(value, span)?;
                    let place = self.place_at(target, offset, pointee, span)?;
                    self.read_resolved(&place, span)?
                }
                None => {
                    return Err(self.fault(
                        FaultKind::ArgumentCount {
                            expected: 1,
                            found: 0,
                        },
                        span,
                    ));
                }
            };
            let instance = self.code_instance(&callee, span)?;
            return self.call_indirect(instance, args[1..].to_vec(), span);
        }
        let TyKind::Adt {
            adt, args: substs, ..
        } = self.kind(self_ty)
        else {
            return Err(self.unsupported(
                "call through a function-trait bound whose self type is not a closure",
                span,
            ));
        };
        let Some(closure) = self.env.closure_for_adt(adt) else {
            return Err(self.fault(
                FaultKind::ValueShape {
                    operation: "call through a function-trait bound",
                    found: "an aggregate that is not a closure",
                },
                span,
            ));
        };
        self.call(Instance::new(closure, substs), args, span)
    }

    /// Reads an integer argument of an allocator call.
    fn usize_arg(&self, value: &ConstValue, span: Span) -> Result<u64, VmError> {
        match value {
            ConstValue::Int { bits, .. } => Ok(*bits as u64),
            other => Err(self.fault(
                FaultKind::ValueShape {
                    operation: "allocator argument",
                    found: shape(other),
                },
                span,
            )),
        }
    }

    /// Reads a pointer argument of an allocator call.
    fn pointer_arg(&self, value: &ConstValue, span: Span) -> Result<(AllocId, u64), VmError> {
        match value {
            ConstValue::RawPtr { target, offset, .. } | ConstValue::Ref { target, offset, .. } => {
                Ok((*target, *offset))
            }
            other => Err(self.shape_fault("pointer", shape(other), span)),
        }
    }

    /// Returns the place a pointer names at a byte offset.
    pub(crate) fn place_at(
        &mut self,
        target: AllocId,
        offset: u64,
        ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        if self.store.heap_of(target).is_none() {
            // An address with no storage behind it is a pointer the program built
            // from an integer: it can be carried, and no access through it works.
            if let Some(address) = self.store.address_of(target) {
                return Err(self.fault(
                    FaultKind::AddressOnlyPointer {
                        address: address.wrapping_add(offset),
                    },
                    span,
                ));
            }
            // A slot read through a pointer of its own type at its own start is
            // the same value the tree holds, so the tree answers it; a byte offset
            // or a narrower type needs bytes, which means the value moves into a
            // region first.
            if offset == 0 && self.store.ty(target) == Some(ty) {
                return Ok(Resolved::Slot {
                    alloc: target,
                    path: Vec::new(),
                    ty,
                });
            }
            self.promote_slot(target, span)?;
        }
        let base = self
            .store
            .heap_of(target)
            .ok_or_else(|| self.fault(FaultKind::InvalidPlace, span))?;
        Ok(Resolved::Heap {
            cell: target,
            base,
            offset,
            ty,
        })
    }

    /// Reads the first live element index of a partially consumed array.
    fn element_index(&mut self, operand: &Operand, span: Span) -> Result<u64, VmError> {
        match self.read_operand(operand, span)? {
            ConstValue::Int { bits, .. } => Ok(bits as u64),
            other => Err(self.fault(
                FaultKind::ValueShape {
                    operation: "drop of remaining elements",
                    found: shape(&other),
                },
                span,
            )),
        }
    }

    /// Builds the pointer value an allocator returns.
    fn pointer_value(
        &self,
        cell: AllocId,
        offset: u64,
        ret: Option<TyId>,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let ty = ret.ok_or_else(|| self.fault(FaultKind::MissingBody, span))?;
        let TyKind::RawPtr { kind, pointee } = self.kind(ty) else {
            return Err(self.fault(
                FaultKind::ValueShape {
                    operation: "allocator return",
                    found: "a value that is not a pointer",
                },
                span,
            ));
        };
        Ok(ConstValue::RawPtr {
            target: cell,
            offset,
            pointee,
            mutable: matches!(kind, seal_ty::RawPtrKind::Mut),
        })
    }

    /// Returns the body of one instance, specialized when it has arguments.
    pub(crate) fn body_for(&self, instance: Instance, span: Span) -> Result<Body, VmError> {
        let body = self
            .env
            .body_of(instance.def)
            .ok_or_else(|| self.fault(FaultKind::MissingBody, span))?;
        if self.env.types().substs_args(instance.args).is_empty() {
            Ok(body.clone())
        } else {
            Ok(seal_mir::instantiate_body(self.env.types(), body, instance))
        }
    }

    /// Walks blocks until the frame returns.
    fn execute(&mut self, body: &Body) -> Result<ConstValue, VmError> {
        let mut block = body.entry;
        loop {
            let span = body
                .blocks
                .get(block)
                .map(|basic| basic.terminator.span)
                .ok_or_else(|| {
                    self.fault(
                        FaultKind::MissingBlock {
                            block: block.index(),
                        },
                        self.entry_span,
                    )
                })?;
            self.charge_step(span)?;
            if let Some(frame) = self.frames.last_mut() {
                frame.block = block;
                frame.span = span;
            }
            if let Some(trace) = self.trace.as_mut() {
                let def = self
                    .frames
                    .last()
                    .map(|frame| frame.def)
                    .unwrap_or(body.owner);
                trace.push(TraceEvent {
                    def,
                    block: block.index(),
                    span,
                });
            }
            let basic = &body.blocks[block];
            for statement in &basic.statements {
                self.statement(statement)?;
            }
            match &basic.terminator.kind {
                TerminatorKind::Goto(next) => block = *next,
                TerminatorKind::SwitchInt {
                    discriminant,
                    targets,
                    otherwise,
                } => {
                    let value = self.read_operand(discriminant, basic.terminator.span)?;
                    let bits = value.bits();
                    block = targets
                        .iter()
                        .find(|target| target.value == u128::from(bits))
                        .map(|target| target.target)
                        .unwrap_or(*otherwise);
                }
                TerminatorKind::Return => {
                    let frame = self
                        .frames
                        .last()
                        .ok_or_else(|| self.fault(FaultKind::MissingBody, basic.terminator.span))?;
                    let slot = *frame.locals.first().ok_or_else(|| {
                        self.fault(FaultKind::InvalidPlace, basic.terminator.span)
                    })?;
                    // A return place something took a reference into was promoted
                    // to a heap region, so it is read the way any heap place is.
                    let ty = body.locals
                        [seal_mir::LocalId::from_u32(0).expect("the return place is a local")]
                    .ty;
                    return match self.store.heap_of(slot) {
                        Some(base) => self.load_bytes(base, 0, ty, basic.terminator.span),
                        None => self
                            .store
                            .take(slot)
                            .map_err(|kind| self.fault(kind, basic.terminator.span)),
                    };
                }
                TerminatorKind::Panic { message } => {
                    return Err(self.panic(message.clone(), None, basic.terminator.span));
                }
                TerminatorKind::IndexOutOfBounds { length } => {
                    let value = self.read_operand(length, basic.terminator.span)?;
                    return match value {
                        ConstValue::Int { bits, .. } => Err(self.panic(
                            format!("index out of bounds: the length is {bits}"),
                            None,
                            basic.terminator.span,
                        )),
                        other => Err(self.fault(
                            FaultKind::ValueShape {
                                operation: "index out of bounds",
                                found: shape(&other),
                            },
                            basic.terminator.span,
                        )),
                    };
                }
                TerminatorKind::PanicValue { message } => {
                    let value = self.read_operand(message, basic.terminator.span)?;
                    return match value {
                        ConstValue::Str { value, ty } => Err(self.panic(
                            self.env.interner().resolve(value).to_owned(),
                            Some(ty),
                            basic.terminator.span,
                        )),
                        other => Err(self.fault(
                            FaultKind::ValueShape {
                                operation: "panic",
                                found: shape(&other),
                            },
                            basic.terminator.span,
                        )),
                    };
                }
                TerminatorKind::Exit { .. } => {
                    return Err(self.fault(FaultKind::ProcessExit, basic.terminator.span));
                }
                TerminatorKind::Unreachable => {
                    return Err(self.fault(FaultKind::Unreachable, basic.terminator.span));
                }
            }
        }
    }

    fn statement(&mut self, statement: &Statement) -> Result<(), VmError> {
        match &statement.kind {
            StatementKind::Assign { place, rvalue } => {
                let destination = self.resolve_place(place, statement.span)?;
                let value = self.eval_rvalue(rvalue, statement.span)?;
                self.write_resolved(&destination, value, statement.span)
            }
            StatementKind::Drop { place, kind } => {
                let resolved = self.resolve_place(place, statement.span)?;
                // A scope drop may name a place that was already moved out; drop
                // elaboration does not need the VM to distinguish it, so a dead
                // place is a no-op rather than a fault.
                if matches!(kind, DropKind::Scope) && !self.is_initialized(&resolved) {
                    return Ok(());
                }
                self.drop_place(&resolved, statement.span)
            }
            StatementKind::Forget { place } => {
                let resolved = self.resolve_place(place, statement.span)?;
                self.take_resolved(&resolved, statement.span).map(|_| ())
            }
            StatementKind::DropInPlace { pointer, ty } => {
                let value = self.read_operand(pointer, statement.span)?;
                // A slice's pointee has no size, so its glue drops each element
                // where it lies rather than one value at the address.
                if let TyKind::Slice { element } = self.kind(*ty) {
                    let (target, offset, length) = match &value {
                        ConstValue::Slice {
                            target,
                            offset,
                            length,
                            ..
                        }
                        | ConstValue::RawSlice {
                            target,
                            offset,
                            length,
                            ..
                        } => (*target, *offset, *length),
                        other => {
                            return Err(self.shape_fault(
                                "drop of a slice",
                                shape(other),
                                statement.span,
                            ));
                        }
                    };
                    return self.drop_slice(target, offset, length, element, statement.span);
                }
                let (target, offset) = self.pointer_arg(&value, statement.span)?;
                let place = self.place_at(target, offset, *ty, statement.span)?;
                self.drop_place(&place, statement.span)
            }
            StatementKind::DropRemaining { place, from } => {
                let resolved = self.resolve_place(place, statement.span)?;
                let start = self.element_index(from, statement.span)?;
                let ty = resolved.ty();
                let TyKind::Array { element, length } = self.kind(ty) else {
                    return Err(self.fault(
                        FaultKind::ValueShape {
                            operation: "drop of remaining elements",
                            found: "a value that is not an array",
                        },
                        statement.span,
                    ));
                };
                let Some(length) = self.env.types().const_to_u64(length) else {
                    return Err(self.unsupported("array length is not concrete", statement.span));
                };
                for index in start..length {
                    let child = self.element_place(&resolved, index, element, statement.span)?;
                    self.drop_place(&child, statement.span)?;
                }
                self.take_resolved(&resolved, statement.span).map(|_| ())
            }
        }
    }

    fn eval_rvalue(&mut self, rvalue: &Rvalue, span: Span) -> Result<ConstValue, VmError> {
        match rvalue {
            Rvalue::Use(operand) => self.read_operand(operand, span),
            Rvalue::Cast {
                kind, operand, to, ..
            } => {
                let value = self.read_operand(operand, span)?;
                match kind {
                    // A pointer and an integer are convertible only through the
                    // value model, which knows what a cell is; the scalar rules in
                    // `ops` never see an address.
                    seal_ty::CastKind::IntToRaw => self.integer_pointer(value, *to, span),
                    seal_ty::CastKind::RawToInt => self.pointer_integer(value, *to, span),
                    seal_ty::CastKind::RawToRef => {
                        let seal_ty::TyKind::Ref { kind, .. } = self.kind(*to) else {
                            return Err(self.shape_fault(
                                "pointer-to-reference cast",
                                "a target that is not a reference",
                                span,
                            ));
                        };
                        self.view(value, kind, *to, span)
                    }
                    other => ops::cast(self.env.types(), self.pointer_width, *other, value, *to)
                        .map_err(|error| self.map_op_error(error, span)),
                }
            }
            Rvalue::Binary { op, lhs, rhs, .. } => {
                let left = self.read_operand(lhs, span)?;
                let right = self.read_operand(rhs, span)?;
                // Equality is structural, so it reads aggregate contents rather
                // than scalar bits; every other operator is scalar.
                if matches!(op, seal_mir::BinOp::Eq | seal_mir::BinOp::Ne) {
                    let equal = self.values_equal(&left, &right, span)?;
                    return Ok(ConstValue::Bool(equal == matches!(op, seal_mir::BinOp::Eq)));
                }
                ops::binary(self.env.types(), self.pointer_width, *op, left, right)
                    .map_err(|error| self.map_op_error(error, span))
            }
            Rvalue::Unary { op, operand } => {
                let value = self.read_operand(operand, span)?;
                ops::unary(self.env.types(), self.pointer_width, *op, value)
                    .map_err(|error| self.map_op_error(error, span))
            }
            Rvalue::Aggregate { kind, fields } => {
                let mut values = Vec::with_capacity(fields.len());
                for (field, operand) in fields {
                    values.push((*field, self.read_operand(operand, span)?));
                }
                Ok(match kind {
                    seal_mir::AggregateKind::Struct { adt, args } => ConstValue::Struct {
                        adt: *adt,
                        args: *args,
                        fields: values,
                    },
                    seal_mir::AggregateKind::Variant { adt, variant, args } => {
                        ConstValue::Variant {
                            adt: *adt,
                            variant: *variant,
                            args: *args,
                            fields: values,
                        }
                    }
                    seal_mir::AggregateKind::Union { adt, field, args } => {
                        let mut values = values.into_iter();
                        let (_, value) = values.next().ok_or_else(|| {
                            self.fault(
                                FaultKind::ValueShape {
                                    operation: "union aggregate",
                                    found: "no member",
                                },
                                span,
                            )
                        })?;
                        ConstValue::Union {
                            adt: *adt,
                            args: *args,
                            field: *field,
                            value: Box::new(value),
                        }
                    }
                })
            }
            Rvalue::Tuple { elements, .. } => {
                let mut values = Vec::with_capacity(elements.len());
                for element in elements {
                    values.push(self.read_operand(element, span)?);
                }
                Ok(ConstValue::Tuple(values))
            }
            Rvalue::Array { elements, .. } => {
                let mut values = Vec::with_capacity(elements.len());
                for element in elements {
                    values.push(self.read_operand(element, span)?);
                }
                Ok(ConstValue::Array(values))
            }
            Rvalue::Repeat { value, count, .. } => {
                let value = self.read_operand(value, span)?;
                let Some(count) = self.env.types().const_to_u64(*count) else {
                    return Err(self.unsupported("array repeat count was not specialized", span));
                };
                let count = usize::try_from(count).map_err(|_| {
                    self.fault(
                        FaultKind::ValueShape {
                            operation: "array repeat",
                            found: "a count beyond usize",
                        },
                        span,
                    )
                })?;
                Ok(ConstValue::Array(vec![value; count]))
            }
            Rvalue::Discriminant(place) => {
                let resolved = self.resolve_place(place, span)?;
                let value = self.read_resolved(&resolved, span)?;
                match value {
                    ConstValue::Variant { variant, .. } => Ok(ConstValue::Int {
                        bits: u128::from(variant.index()),
                        ty: self.env.types().uint_ty(UintTy::U32),
                    }),
                    other => Err(self.fault(
                        FaultKind::ValueShape {
                            operation: "discriminant",
                            found: shape(&other),
                        },
                        span,
                    )),
                }
            }
            Rvalue::Ref { place, kind } => {
                let resolved = self.resolve_place(place, span)?;
                let pointee = resolved.ty();
                let (target, offset) = self.address_of_place(&resolved, span)?;
                Ok(ConstValue::Ref {
                    target,
                    offset,
                    pointee,
                    kind: *kind,
                })
            }
            Rvalue::HostCall { def, args, .. } => self.host_call(*def, args, span),
            Rvalue::Call { target, args, .. } => {
                let mut values = Vec::with_capacity(args.len());
                for argument in args {
                    values.push(self.read_operand(argument, span)?);
                }
                match target {
                    CallTarget::Direct {
                        instance,
                        parameters,
                    } => {
                        if values.len() != *parameters {
                            return Err(self.fault(
                                FaultKind::ArgumentCount {
                                    expected: *parameters,
                                    found: values.len(),
                                },
                                span,
                            ));
                        }
                        self.call(*instance, &values, span)
                    }
                    CallTarget::Extern {
                        def, parameters, ..
                    } => self.call_allocator(*def, *parameters, &values, span),
                    CallTarget::FnPtr { receiver, .. } => {
                        let callee = values.remove(0);
                        // A bound call receives a borrow of the pointer; a call
                        // written through the pointer receives the pointer itself.
                        let callee = match receiver {
                            None => callee,
                            Some(_) => {
                                let (target, offset) = self.pointer_arg(&callee, span)?;
                                let pointee = self.pointer_pointee(&callee, span)?;
                                let place = self.place_at(target, offset, pointee, span)?;
                                self.read_resolved(&place, span)?
                            }
                        };
                        let instance = self.code_instance(&callee, span)?;
                        self.call_indirect(instance, values, span)
                    }
                    CallTarget::Closure { instance } => self.call(*instance, &values, span),
                    CallTarget::FnTrait { trait_ref, .. } => {
                        self.call_closure(trait_ref.self_ty, &values, span)
                    }
                    CallTarget::TraitMethod {
                        instance,
                        parameters,
                    } => {
                        if values.len() != *parameters {
                            return Err(self.fault(
                                FaultKind::ArgumentCount {
                                    expected: *parameters,
                                    found: values.len(),
                                },
                                span,
                            ));
                        }
                        // A trait-object receiver dispatches on the value it carries,
                        // which is what makes a default body able to call another
                        // method of the same trait through `*Self`.
                        if matches!(values[0], ConstValue::Dyn { .. }) {
                            return self.dynamic_call(
                                instance.def,
                                values.remove(0),
                                &values,
                                span,
                            );
                        }
                        self.call_trait_method(*instance, &values, span)
                    }
                }
            }
            Rvalue::Len { slice } => self.len(slice, span),
            Rvalue::CallerLocation {
                file,
                line,
                column,
                result_ty,
            } => {
                let file_ty = self.env.types().raw_ptr_ty(self.env.types().str_ty());
                let line_ty = self.env.types().uint_ty(UintTy::U32);
                let file = self.env.interner().intern(file);
                let values = vec![
                    ConstValue::Str {
                        value: file,
                        ty: file_ty,
                    },
                    ConstValue::Int {
                        bits: u128::from(*line),
                        ty: line_ty,
                    },
                    ConstValue::Int {
                        bits: u128::from(*column),
                        ty: line_ty,
                    },
                ];
                match self.kind(*result_ty) {
                    TyKind::Tuple(_) => Ok(ConstValue::Tuple(values)),
                    TyKind::Adt { adt, args, .. } => {
                        let fields = self
                            .env
                            .types()
                            .adt(adt)
                            .fields
                            .iter()
                            .map(|field| field.def)
                            .zip(values)
                            .collect();
                        Ok(ConstValue::Struct {
                            adt: self.env.types().adt(adt).def,
                            args,
                            fields,
                        })
                    }
                    _ => Err(self.fault(
                        FaultKind::ValueShape {
                            operation: "caller location",
                            found: "a value that is not an aggregate",
                        },
                        span,
                    )),
                }
            }
            Rvalue::ModulePath { path, result_ty } => Ok(ConstValue::Str {
                value: self.env.interner().intern(path),
                ty: *result_ty,
            }),
            Rvalue::SliceRef {
                base,
                start,
                end,
                kind,
                ..
            } => self.slice_ref(base, start.as_ref(), end.as_ref(), *kind, span),
            Rvalue::StrView {
                kind,
                base,
                start,
                end,
                ty,
            } => self.str_view(*kind, base, start.as_ref(), end.as_ref(), *ty, span),
            Rvalue::TypeInfo {
                query,
                ty,
                path,
                arg,
                result_ty,
            } => {
                let arg = match arg {
                    Some(arg) => Some(self.read_operand(arg, span)?),
                    None => None,
                };
                self.type_info(*query, *ty, path, arg, *result_ty, span)
            }
            Rvalue::Intrinsic {
                method,
                receiver,
                args,
                ..
            } => self.intrinsic(*method, receiver, args, span),
            Rvalue::DynamicCall {
                method,
                receiver,
                args,
                ..
            } => {
                let object = self.read_operand(receiver, span)?;
                let mut values = Vec::with_capacity(args.len());
                for argument in args {
                    values.push(self.read_operand(argument, span)?);
                }
                self.dynamic_call(*method, object, &values, span)
            }
            Rvalue::IndirectCall { .. } => Err(self.unsupported("indirect call", span)),
            Rvalue::MakeTraitObject {
                source, target_ty, ..
            } => {
                let value = self.read_operand(source, span)?;
                let (target, offset) = self.pointer_arg(&value, span)?;
                let concrete = self.pointer_pointee(&value, span)?;
                let trait_ref = self.object_trait_ref(*target_ty, concrete, span)?;
                Ok(ConstValue::Dyn {
                    data: target,
                    data_offset: offset,
                    concrete,
                    trait_ref,
                })
            }
            Rvalue::MakeUnsized { .. } => Err(self.unsupported("unsizing coercion", span)),
            Rvalue::CoerceUnsized { .. } => Err(self.unsupported("owning-wrapper coercion", span)),
            Rvalue::OwnedView {
                source, kind, ty, ..
            }
            | Rvalue::RawView {
                source, kind, ty, ..
            } => {
                let value = self.read_operand(source, span)?;
                self.view(value, *kind, *ty, span)
            }
        }
    }

    pub(crate) fn read_operand(
        &mut self,
        operand: &Operand,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        match operand {
            Operand::Constant(constant) => self.constant_value(*constant, span),
            Operand::Copy(place) => {
                let resolved = self.resolve_place(place, span)?;
                self.read_resolved(&resolved, span)
            }
            Operand::Move(place) => {
                let resolved = self.resolve_place(place, span)?;
                self.take_resolved(&resolved, span)
            }
            Operand::Const(reference) => self.constant_item(*reference, span),
        }
    }

    /// Runs the initializer of a constant item and returns its value.
    ///
    /// A constant item is a body like any other: it has no parameters and
    /// returns its value. Running it here keeps one evaluator for both a
    /// function and a constant, so a constant that calls a function and a
    /// function that reads a constant agree by construction.
    ///
    /// An associated constant names its declaration and the trait reference
    /// that selects the implementation. The implementation's definition is the
    /// body to run; when the implementation inherits the trait's default, the
    /// declaration's own body is the one that runs.
    fn constant_item(&mut self, reference: ConstRef, span: Span) -> Result<ConstValue, VmError> {
        match reference {
            ConstRef::Def { def, substs } => self.call(Instance::new(def, substs), &[], span),
            ConstRef::Projection {
                constant,
                trait_ref,
            } => {
                let Some((implementation, arguments)) = self.env.select_trait_impl(trait_ref)
                else {
                    return Err(self.unsupported(
                        "read of an associated constant whose implementation is not selected",
                        span,
                    ));
                };
                if let Some((_, def)) = implementation
                    .assoc_consts
                    .iter()
                    .find(|(declaration, _)| *declaration == constant)
                {
                    let substs = self.env.types().generic_substs(&arguments);
                    return self.call(Instance::new(*def, substs), &[], span);
                }
                let mut arguments = vec![seal_ty::GenericArg::Type(trait_ref.self_ty)];
                arguments.extend(self.env.types().substs_args(trait_ref.args));
                let substs = self.env.types().generic_substs(&arguments);
                self.call(Instance::new(constant, substs), &[], span)
            }
        }
    }

    fn constant_value(&mut self, constant: Constant, span: Span) -> Result<ConstValue, VmError> {
        match constant {
            Constant::Int { value, ty } => {
                let (bits, _) = ops::int_info(self.env.types(), self.pointer_width, ty)
                    .ok_or_else(|| {
                        self.fault(
                            FaultKind::ValueShape {
                                operation: "integer literal",
                                found: "a non-integer type",
                            },
                            span,
                        )
                    })?;
                Ok(ConstValue::Int {
                    bits: truncate(value, bits),
                    ty,
                })
            }
            Constant::Float { value, ty } => {
                let width = ops::float_width(self.env.types(), ty).ok_or_else(|| {
                    self.fault(
                        FaultKind::ValueShape {
                            operation: "float literal",
                            found: "a non-float type",
                        },
                        span,
                    )
                })?;
                Ok(ConstValue::Float {
                    bits: float_bits(value, width),
                    ty,
                })
            }
            Constant::Bool(value) => Ok(ConstValue::Bool(value)),
            Constant::Char(value) => Ok(ConstValue::Char(value)),
            Constant::Str { value, ty } => Ok(ConstValue::Str { value, ty }),
            Constant::CStr { value, .. } => Ok(ConstValue::RawStrData {
                value,
                offset: 0,
                mutable: false,
            }),
            // A function address is a code cell: one address per instance, so two
            // occurrences of the same function compare equal and no host address
            // ever becomes a value.
            Constant::FunctionAddr { instance, ty } | Constant::ClosureFnPtr { instance, ty } => {
                let cell = self.store.push_code(instance);
                Ok(ConstValue::RawPtr {
                    target: cell,
                    offset: 0,
                    pointee: ty,
                    mutable: false,
                })
            }
            Constant::Unit => Ok(ConstValue::Unit),
            Constant::ConstParam { .. } => {
                Err(self.unsupported("const parameter was not specialized", span))
            }
            Constant::ConstArg(argument) => match argument {
                seal_ty::ConstArg::Value { ty, value } => match value {
                    seal_ty::ConstScalar::Bool(value) => Ok(ConstValue::Bool(value)),
                    seal_ty::ConstScalar::Char(value) => Ok(ConstValue::Char(value)),
                    seal_ty::ConstScalar::Int(bits) => Ok(ConstValue::Int { bits, ty }),
                },
                seal_ty::ConstArg::Param(_)
                | seal_ty::ConstArg::Unevaluated { .. }
                | seal_ty::ConstArg::Hole { .. }
                | seal_ty::ConstArg::Infer(_)
                | seal_ty::ConstArg::Error => {
                    Err(self.unsupported("const argument was not specialized", span))
                }
            },
        }
    }

    /// Reports whether a value is a valid inhabitant of `ty`'s shape.
    fn accepts(&self, ty: TyId, value: &ConstValue) -> bool {
        match (self.kind(ty), value) {
            (TyKind::Int(_) | TyKind::Uint(_), ConstValue::Int { .. }) => true,
            (TyKind::Float(_), ConstValue::Float { .. }) => true,
            (TyKind::Bool, ConstValue::Bool(_)) => true,
            (TyKind::Char, ConstValue::Char(_)) => true,
            (TyKind::Unit, ConstValue::Unit) => true,
            (TyKind::Tuple(tuple), ConstValue::Tuple(elements)) => {
                self.env.types().tuple_len(tuple) == elements.len()
            }
            (TyKind::Array { .. } | TyKind::Slice { .. }, ConstValue::Array(_)) => true,
            (TyKind::Adt { adt, .. }, ConstValue::Struct { adt: found, .. })
            | (TyKind::Adt { adt, .. }, ConstValue::Variant { adt: found, .. })
            | (TyKind::Adt { adt, .. }, ConstValue::Union { adt: found, .. }) => {
                self.env.types().adt(adt).def == *found
            }
            (TyKind::Ref { .. }, ConstValue::Ref { .. }) => true,
            // A `*str` or `*[T]` is a reference in the type system and a fat pointer
            // in the value tree, so the pointee decides which value is accepted.
            (TyKind::Ref { pointee, .. }, ConstValue::Str { .. }) => {
                matches!(self.kind(pointee), TyKind::Str)
            }
            (TyKind::Ref { pointee, .. }, ConstValue::Slice { .. }) => {
                matches!(self.kind(pointee), TyKind::Slice { .. } | TyKind::Str)
            }
            // A `*str` over allocator-owned bytes is a byte range, because the
            // bytes live in the heap rather than in an interned literal.
            (TyKind::RawPtr { pointee, .. }, ConstValue::Slice { .. }) => {
                matches!(self.kind(pointee), TyKind::Slice { .. } | TyKind::Str)
            }
            (TyKind::Str, ConstValue::Slice { .. }) => true,
            (TyKind::RawPtr { .. }, ConstValue::RawPtr { .. }) => true,
            (TyKind::FnPtr(_), ConstValue::RawPtr { .. }) => true,
            // A trait-object pointer names the object in one word pair, like a
            // slice names its data and length.
            (TyKind::RawPtr { .. } | TyKind::Ref { .. }, ConstValue::Dyn { .. }) => true,
            (TyKind::Str, ConstValue::Str { .. }) => true,
            _ => false,
        }
    }
}

fn truncate(value: u128, bits: u32) -> u128 {
    if bits >= 128 {
        value
    } else {
        value & ((1u128 << bits) - 1)
    }
}

fn float_bits(value: f64, width: u32) -> u64 {
    if width == 32 {
        u64::from((value as f32).to_bits())
    } else {
        value.to_bits()
    }
}

/// Converts a byte offset into the delta a pointer accepts.
fn byte_delta(offset: u64) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}
