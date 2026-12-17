//! On-demand evaluation of type-level constant expressions.
//!
//! The type checker normalizes types without knowing how to run constant
//! evaluation. This crate implements the [`ConstEvaluator`] boundary above the
//! type checker, MIR, and constant interpreter: each closed anonymous const
//! expression is type-checked, lowered, and evaluated once, and the result or
//! failure is cached for the rest of the compilation.

#![warn(missing_docs)]

use std::cell::RefCell;

use seal_const_eval::{ConstProgram, ConstValue};
use seal_def::{DefId, DefKind};
use seal_diagnostics::DiagCtxt;
use seal_error_codes as codes;
use seal_hash::{Fingerprint, FxHashMap, FxHashSet, stable_hash_of};
use seal_hir::Hir;
use seal_mir::{Body, CallTarget, Constant, Mir, Operand, Rvalue, StatementKind, TerminatorKind};
use seal_symbol::Interner;
use seal_ty::{
    ConstArg, ConstEvalOutcome, ConstEvaluator, ConstRef, ConstScalar, GenericArg, Instance,
    SubstsId, TyId, TyKind,
};
use seal_typeck::TypeckResults;

/// The cached verdict for one definition's body.
#[derive(Clone)]
enum BodyEntry {
    /// The checked and lowered generic body.
    Ready(Body),
    /// Checking or lowering this body already emitted a diagnostic.
    Failed,
}

/// The cached verdict for one evaluated const expression instance.
#[derive(Clone, Copy)]
enum EvalEntry {
    /// Evaluation is in progress; a second request is a dependency cycle.
    Checking,
    /// The expression produced a concrete scalar.
    Done(ConstArg),
    /// Evaluation failed and already emitted its diagnostic.
    Failed,
}

/// The identity of one evaluated type-level expression.
type EvalKey = (DefId, SubstsId, u8);

/// Interior state of one query session.
#[derive(Default)]
struct QueryState {
    bodies: FxHashMap<DefId, BodyEntry>,
    results: FxHashMap<EvalKey, EvalEntry>,
    stack: Vec<EvalKey>,
    reported_cycles: FxHashSet<EvalKey>,
}

/// Evaluates closed type-level const expressions through the full pipeline.
///
/// One query instance caches checked bodies, lowered MIR bodies, and evaluated
/// values. A failed evaluation is cached as a failure, so normalizing the same
/// expression twice reports its diagnostic once.
pub struct ConstQuery<'a> {
    hir: &'a Hir,
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    pointer_width: u8,
    declarations: &'a TypeckResults,
    state: RefCell<QueryState>,
}

impl<'a> ConstQuery<'a> {
    /// Creates a query that checks on-demand bodies against `declarations`.
    pub fn new(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        declarations: &'a TypeckResults,
    ) -> Self {
        Self {
            hir,
            dcx,
            interner,
            pointer_width,
            declarations,
            state: RefCell::new(QueryState::default()),
        }
    }

    /// Returns a semantic fingerprint of every body and value this query has
    /// resolved, so an incremental caller can invalidate results that depended
    /// on a type-level constant value.
    pub fn fingerprint(&self) -> Fingerprint {
        let state = self.state.borrow();
        let width = self.pointer_width;
        let mut entries: Vec<String> = vec![format!("width:{width}")];
        for ((def, args, eval_width), result) in &state.results {
            let verdict = match result {
                EvalEntry::Checking => "checking".to_string(),
                EvalEntry::Done(value) => format!("done:{value:?}"),
                EvalEntry::Failed => "failed".to_string(),
            };
            entries.push(format!(
                "eval:{}:{}:{eval_width}:{verdict}",
                def.index(),
                args.index()
            ));
        }
        for (def, entry) in &state.bodies {
            match entry {
                BodyEntry::Ready(body) => {
                    let structure = stable_hash_of(&format!("{body:?}"));
                    entries.push(format!(
                        "body-ready:{}:{width}:{:032x}",
                        def.index(),
                        structure.as_u128()
                    ));
                }
                BodyEntry::Failed => {
                    entries.push(format!("body-failed:{}:{width}", def.index()));
                }
            }
        }
        entries.sort();
        stable_hash_of(&entries)
    }

    /// Returns the cached value of one closed expression, evaluating it on the
    /// first request.
    fn evaluate(&self, def: DefId, args: SubstsId) -> ConstEvalOutcome {
        let key = (def, args, self.pointer_width);
        {
            let mut state = self.state.borrow_mut();
            match state.results.get(&key).copied() {
                Some(EvalEntry::Done(value)) => return ConstEvalOutcome::Value(value),
                Some(EvalEntry::Failed) => return ConstEvalOutcome::Error,
                Some(EvalEntry::Checking) => {
                    let first = state.reported_cycles.insert(key);
                    drop(state);
                    if first {
                        self.report_cycle(def, args);
                    }
                    return ConstEvalOutcome::Error;
                }
                None => {
                    state.results.insert(key, EvalEntry::Checking);
                    state.stack.push(key);
                }
            }
        }
        let result = self.evaluate_uncached(def, args);
        let mut state = self.state.borrow_mut();
        state.stack.retain(|entry| *entry != key);
        match result {
            Ok(value) => {
                state.results.insert(key, EvalEntry::Done(value));
                ConstEvalOutcome::Value(value)
            }
            Err(()) => {
                state.results.insert(key, EvalEntry::Failed);
                ConstEvalOutcome::Error
            }
        }
    }

    /// Evaluates one expression without consulting the result cache.
    fn evaluate_uncached(&self, def: DefId, args: SubstsId) -> Result<ConstArg, ()> {
        let tcx = self.hir.ty_ctxt();
        if !const_args_closed(tcx, args) {
            return Err(());
        }
        let mut mir = Mir::new();
        let mut seen: FxHashSet<DefId> = FxHashSet::default();
        let mut queue = vec![def];
        while let Some(current) = queue.pop() {
            if !seen.insert(current) {
                continue;
            }
            let body = self.ensure_body(current)?;
            let mut dependencies = Vec::new();
            collect_body_dependencies(self.hir, &body, &mut dependencies);
            mir.push_body(body);
            for dependency in dependencies {
                if !seen.contains(&dependency) {
                    queue.push(dependency);
                }
            }
        }
        let instance = Instance::new(def, args);
        let program = seal_const_eval::evaluate_instances_with_evaluator(
            self.hir,
            &mir,
            self.dcx,
            self.interner,
            self.pointer_width,
            ConstProgram::default(),
            &[instance],
            Some(self),
        );
        let Some(value) = program.const_value(instance) else {
            return Err(());
        };
        scalar_to_const_arg(self.hir, def, args, value)
    }

    /// Type-checks and lowers one body, caching the result.
    fn ensure_body(&self, def: DefId) -> Result<Body, ()> {
        {
            let state = self.state.borrow();
            if let Some(entry) = state.bodies.get(&def) {
                return match entry {
                    BodyEntry::Ready(body) => Ok(body.clone()),
                    BodyEntry::Failed => Err(()),
                };
            }
        }
        let Some(body_id) = self.hir.body_id_of(def) else {
            self.state
                .borrow_mut()
                .bodies
                .insert(def, BodyEntry::Failed);
            return Err(());
        };
        let body = self.hir.body(body_id).clone();
        if body.kind == seal_hir::BodyKind::Closure {
            self.state
                .borrow_mut()
                .bodies
                .insert(def, BodyEntry::Failed);
            return Err(());
        }
        let errors_before = self.dcx.error_count();
        let checked = seal_typeck::check_body_with_evaluator(
            self.hir,
            self.dcx,
            self.interner,
            self.pointer_width,
            self.declarations,
            body_id,
            self,
        );
        if self.dcx.error_count() > errors_before {
            self.state
                .borrow_mut()
                .bodies
                .insert(def, BodyEntry::Failed);
            return Err(());
        }
        let lowered =
            seal_mir::lower_body_with_declarations(self.hir, &checked, self.declarations, &body);
        self.state
            .borrow_mut()
            .bodies
            .insert(def, BodyEntry::Ready(lowered.clone()));
        Ok(lowered)
    }

    /// Reports a cycle that the evaluator itself closed while checking a body.
    fn report_cycle(&self, def: DefId, args: SubstsId) {
        let tcx = self.hir.ty_ctxt();
        let name = self.interner.resolve(self.hir.definitions().name(def));
        let mut chain = Vec::new();
        let state = self.state.borrow();
        for (entry_def, entry_args, _) in &state.stack {
            let entry_name = self
                .interner
                .resolve(self.hir.definitions().name(*entry_def));
            let rendered = tcx.display_generic_arg_with(
                GenericArg::Const(ConstArg::Unevaluated {
                    def: *entry_def,
                    args: *entry_args,
                }),
                self.interner,
            );
            let _ = entry_name;
            chain.push(rendered);
        }
        drop(state);
        let _ = args;
        let span = self.hir.definitions().get(def).span;
        let code = if self.hir.definitions().kind(def) == DefKind::ConstExpr {
            codes::E4038
        } else {
            codes::E4007
        };
        let mut builder = self
            .dcx
            .error(format!(
                "constant evaluation cycle while evaluating `{name}`"
            ))
            .code(code.diag_code())
            .primary(span, "this constant expression depends on itself");
        if !chain.is_empty() {
            builder = builder.note(format!("evaluation chain: {}", chain.join(" -> ")));
        }
        builder.emit();
    }
}

impl ConstEvaluator for ConstQuery<'_> {
    fn evaluate_const(&self, def: DefId, args: SubstsId) -> ConstEvalOutcome {
        self.evaluate(def, args)
    }
}

/// Returns `true` when `args` contains no parameter, hole, or unevaluated
/// expression.
fn const_args_closed(tcx: &seal_ty::TyCtxt, args: SubstsId) -> bool {
    tcx.substs_args(args)
        .into_iter()
        .all(|argument| match argument {
            GenericArg::Type(ty) => type_closed(tcx, ty),
            GenericArg::Const(value) => match value {
                ConstArg::Value { ty, .. } => type_closed(tcx, ty),
                ConstArg::Error => true,
                ConstArg::Param(_)
                | ConstArg::Unevaluated { .. }
                | ConstArg::Hole { .. }
                | ConstArg::Infer(_) => false,
            },
        })
}

/// Returns `true` when `ty` contains no parameter, inference variable, or
/// unresolved projection.
fn type_closed(tcx: &seal_ty::TyCtxt, ty: TyId) -> bool {
    match tcx.kind(ty) {
        TyKind::Param(_) | TyKind::Infer(_) => false,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => type_closed(tcx, pointee),
        TyKind::Slice { element } => type_closed(tcx, element),
        TyKind::Array { element, length } => {
            type_closed(tcx, element)
                && match length {
                    ConstArg::Value { ty, .. } => type_closed(tcx, ty),
                    ConstArg::Error => true,
                    ConstArg::Param(_)
                    | ConstArg::Unevaluated { .. }
                    | ConstArg::Hole { .. }
                    | ConstArg::Infer(_) => false,
                }
        }
        TyKind::Tuple(tuple) => tcx
            .tuple_elements(tuple)
            .into_iter()
            .all(|element| type_closed(tcx, element)),
        TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => tcx
            .substs_args(args)
            .into_iter()
            .all(|argument| match argument {
                GenericArg::Type(ty) => type_closed(tcx, ty),
                GenericArg::Const(value) => match value {
                    ConstArg::Value { ty, .. } => type_closed(tcx, ty),
                    ConstArg::Error => true,
                    ConstArg::Param(_)
                    | ConstArg::Unevaluated { .. }
                    | ConstArg::Hole { .. }
                    | ConstArg::Infer(_) => false,
                },
            }),
        TyKind::Projection { .. } => tcx
            .concrete_definition(ty)
            .is_some_and(|definition| type_closed(tcx, definition)),
        TyKind::FnPtr(_) => tcx.fn_ptr_parts(ty).is_some_and(|definition| {
            definition
                .params
                .into_iter()
                .all(|parameter| type_closed(tcx, parameter))
                && type_closed(tcx, definition.ret)
        }),
        TyKind::FnSig(id) => {
            let signature = tcx.fn_sig(id);
            signature
                .params
                .into_iter()
                .all(|parameter| type_closed(tcx, parameter))
                && type_closed(tcx, signature.ret)
        }
        TyKind::Unit | TyKind::Never | TyKind::Bool | TyKind::Char | TyKind::Str => true,
        TyKind::Int(_) | TyKind::Uint(_) | TyKind::Float(_) | TyKind::Opaque { .. } => true,
        TyKind::Error => true,
    }
}

/// Converts one interpreter scalar into a typed const argument.
fn scalar_to_const_arg(
    hir: &Hir,
    def: DefId,
    args: SubstsId,
    value: &ConstValue,
) -> Result<ConstArg, ()> {
    let tcx = hir.ty_ctxt();
    let declared = hir.body_ret(def).map(|ty| tcx.substitute(ty, args));
    match value {
        ConstValue::Int { bits, ty } => Ok(ConstArg::Value {
            ty: *ty,
            value: ConstScalar::Int(*bits),
        }),
        ConstValue::Bool(value) => {
            let ty = declared.filter(|ty| matches!(tcx.kind(*ty), TyKind::Bool));
            ty.map(|ty| ConstArg::Value {
                ty,
                value: ConstScalar::Bool(*value),
            })
            .ok_or(())
        }
        ConstValue::Char(value) => {
            let ty = declared.filter(|ty| matches!(tcx.kind(*ty), TyKind::Char));
            ty.map(|ty| ConstArg::Value {
                ty,
                value: ConstScalar::Char(*value),
            })
            .ok_or(())
        }
        _ => Err(()),
    }
}

/// Collects every definition whose body const evaluation may run.
fn collect_body_dependencies(hir: &Hir, body: &Body, out: &mut Vec<DefId>) {
    for block in &body.blocks {
        for statement in &block.statements {
            match &statement.kind {
                StatementKind::Assign { rvalue, .. } => {
                    collect_rvalue_dependencies(hir, rvalue, out);
                }
                StatementKind::Drop { .. } | StatementKind::Forget { .. } => {}
                StatementKind::DropInPlace { pointer, .. } => {
                    collect_operand_dependencies(hir, pointer, out);
                }
                StatementKind::DropRemaining { from, .. } => {
                    collect_operand_dependencies(hir, from, out);
                }
            }
        }
        match &block.terminator.kind {
            TerminatorKind::SwitchInt { discriminant, .. } => {
                collect_operand_dependencies(hir, discriminant, out);
            }
            TerminatorKind::IndexOutOfBounds { length } => {
                collect_operand_dependencies(hir, length, out);
            }
            TerminatorKind::PanicValue { message } => {
                collect_operand_dependencies(hir, message, out);
            }
            TerminatorKind::Exit { code } => collect_operand_dependencies(hir, code, out),
            TerminatorKind::Goto(_)
            | TerminatorKind::Return
            | TerminatorKind::Panic { .. }
            | TerminatorKind::Unreachable => {}
        }
    }
}

fn collect_operand_dependencies(hir: &Hir, operand: &Operand, out: &mut Vec<DefId>) {
    match operand {
        Operand::Copy(_) | Operand::Move(_) => {}
        Operand::Const(reference) => collect_const_ref_dependencies(hir, *reference, out),
        Operand::Constant(constant) => match constant {
            Constant::FunctionAddr { instance, .. } | Constant::ClosureFnPtr { instance, .. } => {
                out.push(instance.def)
            }
            Constant::ConstArg(ConstArg::Unevaluated { def, .. }) => out.push(*def),
            _ => {}
        },
    }
}

fn collect_const_ref_dependencies(hir: &Hir, reference: ConstRef, out: &mut Vec<DefId>) {
    if let Some(instance) = hir.const_instance(reference) {
        out.push(instance.def);
        return;
    }
    match reference {
        ConstRef::Def { def, .. } => out.push(def),
        ConstRef::Projection {
            constant,
            trait_ref,
        } => {
            // A projection over an open parameter selects its implementation
            // only after instantiation. Every implementation of the trait can
            // supply the value, so all of their definitions are lowered into
            // the evaluation program; a trait default is included when it has
            // a body.
            for implementation in hir.trait_impls() {
                if implementation.trait_ref.trait_def != trait_ref.trait_def {
                    continue;
                }
                if let Some(definition) = implementation.assoc_const(constant) {
                    out.push(definition);
                }
            }
            if hir.body_id_of(constant).is_some() {
                out.push(constant);
            }
        }
    }
}

fn collect_target_dependencies(target: CallTarget, out: &mut Vec<DefId>) {
    match target {
        CallTarget::Direct { instance, .. }
        | CallTarget::TraitMethod { instance, .. }
        | CallTarget::Closure { instance } => out.push(instance.def),
        CallTarget::Extern { .. } | CallTarget::FnTrait { .. } | CallTarget::FnPtr { .. } => {}
    }
}

fn collect_rvalue_dependencies(hir: &Hir, rvalue: &Rvalue, out: &mut Vec<DefId>) {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Cast { operand, .. } => {
            collect_operand_dependencies(hir, operand, out);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. }
        | Rvalue::OwnedView { source, .. }
        | Rvalue::RawView { source, .. } => {
            collect_operand_dependencies(hir, source, out);
        }
        Rvalue::Ref { .. } | Rvalue::Discriminant(_) => {}
        Rvalue::SliceRef { start, end, .. } | Rvalue::StrView { start, end, .. } => {
            if let Some(start) = start {
                collect_operand_dependencies(hir, start, out);
            }
            if let Some(end) = end {
                collect_operand_dependencies(hir, end, out);
            }
        }
        Rvalue::HostCall { args, .. } => {
            for argument in args {
                collect_operand_dependencies(hir, argument, out);
            }
        }
        Rvalue::Len { slice } => collect_operand_dependencies(hir, slice, out),
        Rvalue::CallerLocation { .. } | Rvalue::ModulePath { .. } => {}
        Rvalue::TypeInfo { arg, .. } => {
            if let Some(arg) = arg {
                collect_operand_dependencies(hir, arg, out);
            }
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            collect_operand_dependencies(hir, lhs, out);
            collect_operand_dependencies(hir, rhs, out);
        }
        Rvalue::Unary { operand, .. } => collect_operand_dependencies(hir, operand, out),
        Rvalue::Intrinsic { args, .. } => {
            for argument in args {
                collect_operand_dependencies(hir, argument, out);
            }
        }
        Rvalue::DynamicCall { args, .. } => {
            for argument in args {
                collect_operand_dependencies(hir, argument, out);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            collect_operand_dependencies(hir, callee, out);
            for argument in args {
                collect_operand_dependencies(hir, argument, out);
            }
        }
        Rvalue::Call { target, args, .. } => {
            collect_target_dependencies(*target, out);
            for argument in args {
                collect_operand_dependencies(hir, argument, out);
            }
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, field) in fields {
                collect_operand_dependencies(hir, field, out);
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                collect_operand_dependencies(hir, element, out);
            }
        }
        Rvalue::Repeat { value, count, .. } => {
            collect_operand_dependencies(hir, value, out);
            if let ConstArg::Unevaluated { def, .. } = count {
                out.push(*def);
            }
        }
    }
}
