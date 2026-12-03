//! The machine: frames, block walking, and rvalue evaluation.

use seal_def::DefId;
use seal_hir::Hir;
use seal_interp::{AllocId, ConstValue, StepCounter};
use seal_mir::{
    BasicBlockId, Body, CallTarget, Constant, Operand, Rvalue, Statement, StatementKind,
    TerminatorKind,
};
use seal_span::Span;
use seal_symbol::Interner;
use seal_ty::{Instance, TyCtxt, TyId, TyKind, UintTy};

use crate::error::{Backtrace, BudgetView, FaultKind, FrameInfo, PanicReport, VmError};
use crate::limits::Limits;
use crate::ops::{self, OpError};
use crate::store::{Store, shape};
use crate::trace::{Trace, TraceEvent};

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
    pub(crate) hir: &'a Hir,
    pub(crate) mir: &'a seal_mir::Mir,
    pub(crate) interner: &'a Interner,
    pub(crate) tcx: &'a TyCtxt,
    pub(crate) pointer_width: u8,
    pub(crate) limits: Limits,
    pub(crate) steps: StepCounter,
    pub(crate) store: Store,
    pub(crate) frames: Vec<Frame>,
    trace: Option<Trace>,
    entry_span: Span,
}

impl<'a> Machine<'a> {
    /// Creates a machine for one run.
    pub(crate) fn new(
        hir: &'a Hir,
        mir: &'a seal_mir::Mir,
        interner: &'a Interner,
        pointer_width: u8,
        limits: Limits,
        entry_span: Span,
        trace: bool,
    ) -> Self {
        Self {
            hir,
            mir,
            interner,
            tcx: hir.ty_ctxt(),
            pointer_width,
            limits,
            steps: StepCounter::new(limits.steps),
            store: Store::new(),
            frames: Vec::new(),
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
        self.call(instance, args, span)
    }

    /// Returns the budget this run used.
    pub(crate) fn budget(&self) -> BudgetView {
        BudgetView::new(
            self.steps.used(),
            self.steps.limit(),
            self.limits.call_depth,
        )
    }

    /// Returns the execution trace, when one was requested.
    pub(crate) fn trace(&self) -> Trace {
        self.trace.clone().unwrap_or_default()
    }

    /// Returns the type kind of `ty`.
    pub(crate) fn kind(&self, ty: TyId) -> TyKind {
        self.tcx.kind(ty)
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
    fn call(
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
        self.frames.pop();
        result
    }

    /// Returns the body of one instance, specialized when it has arguments.
    fn body_for(&self, instance: Instance, span: Span) -> Result<Body, VmError> {
        let body = self
            .mir
            .body_of(instance.def)
            .ok_or_else(|| self.fault(FaultKind::MissingBody, span))?;
        if self.tcx.substs_args(instance.args).is_empty() {
            Ok(body.clone())
        } else {
            Ok(seal_mir::instantiate_body(self.hir, body, instance))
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
            if !self.steps.charge() {
                return Err(VmError::StepLimit {
                    limit: self.steps.limit(),
                    used: self.steps.used(),
                    backtrace: self.backtrace(span),
                });
            }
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
                    return self
                        .store
                        .take(slot)
                        .map_err(|kind| self.fault(kind, basic.terminator.span));
                }
                TerminatorKind::Panic { message } => {
                    return Err(self.panic(message.clone(), None, basic.terminator.span));
                }
                TerminatorKind::PanicValue { message } => {
                    let value = self.read_operand(message, basic.terminator.span)?;
                    return match value {
                        ConstValue::Str { value, ty } => Err(self.panic(
                            self.interner.resolve(value).to_owned(),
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
            StatementKind::Drop { place, .. } => {
                let resolved = self.resolve_place(place, statement.span)?;
                let ty = resolved.ty;
                if self.tcx.needs_drop(ty) {
                    return Err(self.unsupported(
                        "drop of a value with a destructor (destructors run starting S5)",
                        statement.span,
                    ));
                }
                // A dropless value leaves nothing to do: reading it proves the
                // place exists, and the slot keeps its value for the frame.
                self.read_resolved(&resolved, statement.span).map(|_| ())
            }
            StatementKind::Forget { place } => {
                let resolved = self.resolve_place(place, statement.span)?;
                self.take_resolved(&resolved, statement.span).map(|_| ())
            }
            StatementKind::DropInPlace { .. } => Err(self.unsupported(
                "drop in place (pointee drop glue runs starting S5)",
                statement.span,
            )),
            StatementKind::DropRemaining { .. } => Err(self.unsupported(
                "drop of remaining array elements (runs starting S5)",
                statement.span,
            )),
        }
    }

    fn eval_rvalue(&mut self, rvalue: &Rvalue, span: Span) -> Result<ConstValue, VmError> {
        match rvalue {
            Rvalue::Use(operand) => self.read_operand(operand, span),
            Rvalue::Cast {
                kind, operand, to, ..
            } => {
                let value = self.read_operand(operand, span)?;
                ops::cast(self.tcx, self.pointer_width, *kind, value, *to)
                    .map_err(|error| self.map_op_error(error, span))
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
                ops::binary(self.tcx, self.pointer_width, *op, left, right)
                    .map_err(|error| self.map_op_error(error, span))
            }
            Rvalue::Unary { op, operand } => {
                let value = self.read_operand(operand, span)?;
                ops::unary(self.tcx, self.pointer_width, *op, value)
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
                let count = usize::try_from(*count).map_err(|_| {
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
                        ty: self.tcx.uint_ty(UintTy::U32),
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
                if !resolved.path.is_empty() {
                    return Err(self.unsupported(
                        "reference to a projection (places are structural until S5)",
                        span,
                    ));
                }
                Ok(ConstValue::Ref {
                    target: resolved.alloc,
                    offset: 0,
                    pointee: resolved.ty,
                    kind: *kind,
                })
            }
            Rvalue::Call { target, args, .. } => {
                let CallTarget::Direct {
                    instance,
                    parameters,
                } = target
                else {
                    return Err(
                        self.unsupported(format!("call through {}", call_kind(target)), span)
                    );
                };
                let mut values = Vec::with_capacity(args.len());
                for argument in args {
                    values.push(self.read_operand(argument, span)?);
                }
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
            Rvalue::Len { .. } => Err(self.unsupported("slice length", span)),
            Rvalue::SliceRef { .. } => Err(self.unsupported("slice reference", span)),
            Rvalue::StrView { .. } => Err(self.unsupported("string view", span)),
            Rvalue::TypeInfo { .. } => Err(self.unsupported("type information query", span)),
            Rvalue::Intrinsic { .. } => Err(self.unsupported("intrinsic method", span)),
            Rvalue::DynamicCall { .. } => Err(self.unsupported("dynamic call", span)),
            Rvalue::IndirectCall { .. } => Err(self.unsupported("indirect call", span)),
            Rvalue::MakeTraitObject { .. } => Err(self.unsupported("trait-object coercion", span)),
            Rvalue::MakeUnsized { .. } => Err(self.unsupported("unsizing coercion", span)),
            Rvalue::CoerceUnsized { .. } => Err(self.unsupported("owning-wrapper coercion", span)),
            Rvalue::OwnedView { .. } => Err(self.unsupported("owned view", span)),
            Rvalue::RawView { .. } => Err(self.unsupported("raw view", span)),
        }
    }

    fn read_operand(&mut self, operand: &Operand, span: Span) -> Result<ConstValue, VmError> {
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
            Operand::Const(_) => Err(self.unsupported(
                "read of a constant item (constant programs are not loaded)",
                span,
            )),
        }
    }

    fn constant_value(&self, constant: Constant, span: Span) -> Result<ConstValue, VmError> {
        match constant {
            Constant::Int { value, ty } => {
                let (bits, _) =
                    ops::int_info(self.tcx, self.pointer_width, ty).ok_or_else(|| {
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
                let width = ops::float_width(self.tcx, ty).ok_or_else(|| {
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
            Constant::FunctionAddr { .. } | Constant::ClosureFnPtr { .. } => {
                Err(self.unsupported("function address", span))
            }
            Constant::Unit => Ok(ConstValue::Unit),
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
                self.tcx.tuple_len(tuple) == elements.len()
            }
            (TyKind::Array { .. } | TyKind::Slice { .. }, ConstValue::Array(_)) => true,
            (TyKind::Adt { adt, .. }, ConstValue::Struct { adt: found, .. })
            | (TyKind::Adt { adt, .. }, ConstValue::Variant { adt: found, .. })
            | (TyKind::Adt { adt, .. }, ConstValue::Union { adt: found, .. }) => {
                self.tcx.adt(adt).def == *found
            }
            (TyKind::Ref { .. }, ConstValue::Ref { .. }) => true,
            // A `*str` or `*[T]` is a reference in the type system and a fat pointer
            // in the value tree, so the pointee decides which value is accepted.
            (TyKind::Ref { pointee, .. }, ConstValue::Str { .. }) => {
                matches!(self.kind(pointee), TyKind::Str)
            }
            (TyKind::Ref { pointee, .. }, ConstValue::Slice { .. }) => {
                matches!(self.kind(pointee), TyKind::Slice { .. })
            }
            (TyKind::RawPtr { .. }, ConstValue::RawPtr { .. }) => true,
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

fn call_kind(target: &CallTarget) -> &'static str {
    match target {
        CallTarget::TraitMethod { .. } => "a symbolic trait method",
        CallTarget::Closure { .. } => "a concrete closure",
        CallTarget::FnTrait { .. } => "a function-trait bound",
        CallTarget::Extern { .. } => "an external function",
        CallTarget::FnPtr { .. } => "a function pointer",
        CallTarget::Direct { .. } => "a direct call",
    }
}
