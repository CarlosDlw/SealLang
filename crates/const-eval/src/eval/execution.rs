//! Frame execution: statements, terminators, and operand reads.

use super::*;

impl<'a> Interpreter<'a> {
    pub(super) fn eval_body_frame(
        &mut self,
        owner: DefId,
        instance: Instance,
        body: &Body,
        args: &[ConstValue],
    ) -> Result<ConstValue, EvalError> {
        if self.frames.len() >= self.limits.call_depth {
            return Err(self.error(
                EvalErrorKind::DepthLimit {
                    limit: self.limits.call_depth,
                },
                self.def_span(owner),
            ));
        }
        let mut locals = Vec::with_capacity(body.locals.len());
        for (index, local) in body.locals.iter_enumerated() {
            let size = self
                .layout
                .layout_of(local.ty)
                .map(Layout::size)
                .unwrap_or(0);
            let alloc = self.allocate(
                local.ty,
                None,
                true,
                AllocSource::ConstFnLocal {
                    instance,
                    index: index.index(),
                },
                size,
                local.span,
            )?;
            locals.push(alloc);
        }
        for (index, value) in args.iter().enumerate() {
            let local = locals.get(index + 1).copied().ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("argument count exceeds locals".into()),
                    self.def_span(owner),
                )
            })?;
            self.set_alloc(local, value.clone(), self.def_span(owner))?;
        }
        self.frames.push(Frame { owner, locals });
        let result = self.run_body(body);
        let frame = self.frames.pop();
        let value = result?;
        let frame = frame.ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("missing evaluation frame".into()),
                self.def_span(owner),
            )
        })?;
        if self.escapes(&value, frame.owner) {
            return Err(self.error(EvalErrorKind::EscapingReference, self.def_span(owner)));
        }
        Ok(value)
    }

    pub(super) fn run_body(&mut self, body: &Body) -> Result<ConstValue, EvalError> {
        let mut block = body.entry;
        loop {
            let basic = &body.blocks[block];
            for statement in &basic.statements {
                if !self.steps.charge() {
                    return Err(self.error(
                        EvalErrorKind::StepLimit {
                            limit: self.steps.limit(),
                        },
                        statement.span,
                    ));
                }
                match &statement.kind {
                    StatementKind::Assign { place, rvalue } => {
                        let destination =
                            self.resolve_place(place, statement.span, PlaceAccess::Write)?;
                        let value = self.eval_rvalue(rvalue, statement.span, destination.ty)?;
                        self.write_place(&destination, value, statement.span)?;
                    }
                    StatementKind::Forget { .. } => {
                        // Type checking rejects `mem::forget` in a constant
                        // context because the public function is not `const`.
                        // Reaching this arm means a frontend invariant broke;
                        // never silently accept ownership consumption here.
                        return Err(self.error(
                            EvalErrorKind::Internal(
                                "`mem::forget` reached constant evaluation".to_owned(),
                            ),
                            statement.span,
                        ));
                    }
                    StatementKind::DropInPlace { .. } => {
                        // Type checking rejects the private intrinsic in a
                        // constant context. Reaching this arm means a frontend
                        // invariant broke; never run a destructor here.
                        return Err(self.error(
                            EvalErrorKind::Internal(
                                "`__drop_in_place` reached constant evaluation".to_owned(),
                            ),
                            statement.span,
                        ));
                    }
                    StatementKind::Drop { place, .. }
                    | StatementKind::DropRemaining { place, .. } => {
                        // A destructor is user code, and compile time may only
                        // run the fixed set of operations constant evaluation
                        // models. A type without a destructor drops to nothing,
                        // so those drops are simply skipped.
                        let dropped =
                            self.resolve_place(place, statement.span, PlaceAccess::Read)?;
                        if self.tcx.needs_drop(dropped.ty) {
                            return Err(
                                self.error(EvalErrorKind::DestructorInConstant, statement.span)
                            );
                        }
                    }
                }
            }
            if !self.steps.charge() {
                return Err(self.error(
                    EvalErrorKind::StepLimit {
                        limit: self.steps.limit(),
                    },
                    basic.terminator.span,
                ));
            }
            match &basic.terminator.kind {
                TerminatorKind::Goto(target) => block = *target,
                TerminatorKind::SwitchInt {
                    discriminant,
                    targets,
                    otherwise,
                } => {
                    let value = self.read_operand(discriminant, basic.terminator.span)?;
                    let value = self.as_u128(&value, basic.terminator.span)?;
                    block = targets
                        .iter()
                        .find(|target| target.value == value)
                        .map(|target| target.target)
                        .unwrap_or(*otherwise);
                }
                TerminatorKind::Return => {
                    return self.read_local(Body::return_local(), basic.terminator.span);
                }
                TerminatorKind::Panic { message } => {
                    return Err(
                        self.error(EvalErrorKind::Panic(message.clone()), basic.terminator.span)
                    );
                }
                TerminatorKind::IndexOutOfBounds { length } => {
                    let length = self.read_operand(length, basic.terminator.span)?;
                    let length = self.as_u128(&length, basic.terminator.span)?;
                    return Err(self.error(
                        EvalErrorKind::Panic(format!(
                            "index out of bounds: the length is {length}"
                        )),
                        basic.terminator.span,
                    ));
                }
                TerminatorKind::PanicValue { message } => {
                    let message = self.read_operand(message, basic.terminator.span)?;
                    let text = match message {
                        ConstValue::Str { value, .. } => self.interner.resolve(value).to_owned(),
                        _ => "panic".to_owned(),
                    };
                    return Err(self.error(EvalErrorKind::Panic(text), basic.terminator.span));
                }
                TerminatorKind::Exit { code } => {
                    let code = self.read_operand(code, basic.terminator.span)?;
                    let code = self.as_u128(&code, basic.terminator.span)?;
                    return Err(self.error(
                        EvalErrorKind::Panic(format!(
                            "exit({code}) called during constant evaluation"
                        )),
                        basic.terminator.span,
                    ));
                }
                TerminatorKind::Unreachable => {
                    return Err(self.error(
                        EvalErrorKind::Panic("entered unreachable code".to_owned()),
                        basic.terminator.span,
                    ));
                }
            }
        }
    }

    pub(super) fn read_local(
        &self,
        local: seal_mir::LocalId,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let frame = self.frames.last().ok_or_else(|| {
            self.error(EvalErrorKind::Internal("no frame for local".into()), span)
        })?;
        let alloc = *frame.locals.get(local.index() as usize).ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("local has no allocation".into()),
                span,
            )
        })?;
        let value = &self.memory[alloc].value;
        value.clone().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("read of an uninitialized local".into()),
                span,
            )
        })
    }

    pub(super) fn escapes(&self, value: &ConstValue, owner: DefId) -> bool {
        match value {
            ConstValue::Ref { target, .. }
            | ConstValue::Slice { target, .. }
            | ConstValue::RawPtr { target, .. }
            | ConstValue::RawSlice { target, .. }
            | ConstValue::Dyn { data: target, .. }
            | ConstValue::RawDyn { data: target, .. } => {
                if let AllocSource::ConstFnLocal { instance, .. } = self.memory[*target].source {
                    if instance.def == owner {
                        return true;
                    }
                }
                false
            }
            ConstValue::Tuple(elements) | ConstValue::Array(elements) => {
                elements.iter().any(|element| self.escapes(element, owner))
            }
            ConstValue::Struct { fields, .. } | ConstValue::Variant { fields, .. } => {
                fields.iter().any(|(_, field)| self.escapes(field, owner))
            }
            ConstValue::Union { value, .. } => self.escapes(value, owner),
            ConstValue::Int { .. }
            | ConstValue::Float { .. }
            | ConstValue::Bool(_)
            | ConstValue::Char(_)
            | ConstValue::Unit
            | ConstValue::Str { .. }
            | ConstValue::RawStr { .. }
            | ConstValue::RawStrData { .. } => false,
        }
    }

    pub(super) fn read_operand(
        &mut self,
        operand: &Operand,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        match operand {
            Operand::Constant(constant) => self.constant_value(*constant, span),
            // A reference is resolved to the instantiation whose initializer
            // produced the value: the definition for a module constant, the
            // selected implementation for an associated one.
            Operand::Const(reference) => self.read_reference(*reference, span),
            Operand::Copy(place) | Operand::Move(place) => {
                let resolved = self.resolve_place(place, span, PlaceAccess::Read)?;
                self.read_place(&resolved, span)
            }
        }
    }

    /// Reads the value one constant reference produces.
    pub(super) fn read_reference(
        &mut self,
        reference: seal_ty::ConstRef,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let key = self.key_of(reference, span)?;
        self.read_key(key)
    }

    pub(super) fn read_key(&mut self, key: Key) -> Result<ConstValue, EvalError> {
        self.record_dependency(key.def(), DependencyKind::Value);
        if self.states.get(&key) == Some(&EvalState::Visiting) {
            return Err(self.cycle(key));
        }
        if let Key::Def(def) = key
            && let Some(alloc) = self.static_allocs.get(&def).copied()
            && let Some(value) = self.memory[alloc].value.clone()
        {
            return Ok(value);
        }
        self.eval_key(key)
    }

    pub(super) fn constant_value(
        &self,
        constant: Constant,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        match constant {
            Constant::Int { value, ty } => {
                let (bits, _) = self.integer_info(ty, span)?;
                Ok(ConstValue::Int {
                    bits: ops::truncate(value, bits),
                    ty,
                })
            }
            Constant::Float { value, ty } => {
                let width = self.float_width(ty, span)?;
                Ok(ConstValue::Float {
                    bits: ops::float_bits(value, width),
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
                Err(self.error(EvalErrorKind::FunctionAddress, span))
            }
            Constant::Unit => Ok(ConstValue::Unit),
            Constant::ConstParam { .. } => {
                Err(self.error(EvalErrorKind::NonConcreteArguments, span))
            }
            Constant::ConstArg(argument) => match argument {
                seal_ty::ConstArg::Value { ty, value } => match value {
                    seal_ty::ConstScalar::Bool(value) => Ok(ConstValue::Bool(value)),
                    seal_ty::ConstScalar::Char(value) => Ok(ConstValue::Char(value)),
                    seal_ty::ConstScalar::Int(value) => {
                        let (bits, _) = self.integer_info(ty, span)?;
                        Ok(ConstValue::Int {
                            bits: ops::truncate(value, bits),
                            ty,
                        })
                    }
                },
                seal_ty::ConstArg::Param(_)
                | seal_ty::ConstArg::Unevaluated { .. }
                | seal_ty::ConstArg::Hole { .. }
                | seal_ty::ConstArg::Infer(_)
                | seal_ty::ConstArg::Error => {
                    Err(self.error(EvalErrorKind::NonConcreteArguments, span))
                }
            },
        }
    }

    pub(super) fn integer_info(&self, ty: TyId, span: Span) -> Result<(u32, bool), EvalError> {
        let signed = match self.tcx.kind(ty) {
            TyKind::Int(_) => true,
            TyKind::Uint(_) => false,
            _ => return self.internal("expected an integer type", span),
        };
        let bits = self
            .layout
            .layout_of(ty)
            .map(|layout| (layout.size() * 8) as u32)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        Ok((bits, signed))
    }

    pub(super) fn float_width(&self, ty: TyId, span: Span) -> Result<u32, EvalError> {
        match self.tcx.kind(ty) {
            TyKind::Float(seal_ty::FloatTy::F32) => Ok(32),
            TyKind::Float(seal_ty::FloatTy::F64) => Ok(64),
            _ => self.internal("expected a floating-point type", span),
        }
    }

    pub(super) fn as_u128(&self, value: &ConstValue, span: Span) -> Result<u128, EvalError> {
        match value {
            ConstValue::Int { bits, .. } => Ok(*bits),
            ConstValue::Char(value) => Ok(u128::from(*value as u32)),
            ConstValue::Bool(value) => Ok(u128::from(*value)),
            _ => self.internal("expected an integer value", span),
        }
    }
}
