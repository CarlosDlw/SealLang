//! Body specialization for generic instances.
//!
//! Monomorphization and constant evaluation both need the same substitution:
//! every local type, rvalue type, and call instance in a body replaced by the
//! concrete arguments of one instance. Keeping it here prevents the two phases
//! from drifting apart.

use seal_ty::{
    ConstArg, ConstRef, ConstScalar, GenericArg, Instance, ParamEnv, SubstsId, TyId, TypeView,
};

use crate::body::Body;
use crate::operand::{Constant, Operand};
use crate::rvalue::{AggregateKind, CallTarget, IntrinsicReceiver, Rvalue};
use crate::statement::StatementKind;
use crate::terminator::TerminatorKind;

/// Substitutes an instance's arguments into a type and resolves projections.
///
/// After substitution the type is closed over the instance's parameters, so an
/// associated type it mentions names an implementation and normalizes to the
/// type that implementation chooses. The environment is empty on purpose: there
/// are no generics left to bound, and a projection that survives here is one no
/// implementation resolves, which monomorphization reports.
/// Substitutes, normalizes, and erases every region.
///
/// This is the monomorphization boundary: a region is a contract about loans
/// that no machine value carries, so a specialized body names types whose
/// regions are all erased. The borrow checker ran before this point, when the
/// contract was still visible. The answer comes from the type view, so a run
/// over a frozen program specializes exactly as a run over the live pass does.
fn specialize(tcx: &dyn TypeView, ty: TyId, substs: SubstsId) -> TyId {
    let substituted = tcx.substitute(ty, substs);
    let normalized = tcx.normalize(substituted, &ParamEnv::new()).ty;
    tcx.erase_regions(normalized)
}

/// Returns `body` with every type replaced by the instance's arguments.
///
/// The instantiation is a property of the type context, not of the HIR that
/// built it, so a run over a frozen copy of the tables specializes exactly as a
/// run over the live front end does.
pub fn instantiate_body(tcx: &dyn TypeView, body: &Body, instance: Instance) -> Body {
    let substs = instance.args;
    let mut specialized = body.clone();
    for declaration in &mut specialized.locals {
        declaration.ty = specialize(tcx, declaration.ty, substs);
    }
    for block in &mut specialized.blocks {
        for statement in &mut block.statements {
            match &mut statement.kind {
                StatementKind::Assign { rvalue, .. } => substitute_rvalue(tcx, substs, rvalue),
                // A place names storage, never a type: only operands carry types.
                StatementKind::Drop { .. } | StatementKind::Forget { .. } => {}
                StatementKind::DropInPlace { pointer, ty } => {
                    substitute_operand(tcx, substs, pointer);
                    *ty = tcx.specialize(*ty, substs);
                }
                StatementKind::DropRemaining { from, .. } => substitute_operand(tcx, substs, from),
            }
        }
        match &mut block.terminator.kind {
            TerminatorKind::SwitchInt { discriminant, .. } => {
                substitute_operand(tcx, substs, discriminant);
            }
            TerminatorKind::PanicValue { message } => {
                substitute_operand(tcx, substs, message);
            }
            TerminatorKind::IndexOutOfBounds { length } => {
                substitute_operand(tcx, substs, length);
            }
            TerminatorKind::Exit { code } => substitute_operand(tcx, substs, code),
            TerminatorKind::Goto(_)
            | TerminatorKind::Return
            | TerminatorKind::Panic { .. }
            | TerminatorKind::Unreachable => {}
        }
    }
    specialized
}

fn substitute_rvalue(tcx: &dyn TypeView, substs: SubstsId, rvalue: &mut Rvalue) {
    match rvalue {
        Rvalue::Use(operand) => substitute_operand(tcx, substs, operand),
        Rvalue::HostCall { args, .. } => {
            for arg in args {
                substitute_operand(tcx, substs, arg);
            }
        }
        Rvalue::Cast {
            operand, from, to, ..
        } => {
            substitute_operand(tcx, substs, operand);
            *from = tcx.specialize(*from, substs);
            *to = tcx.specialize(*to, substs);
        }
        Rvalue::MakeTraitObject {
            source,
            source_ty,
            target_ty,
        }
        | Rvalue::MakeUnsized {
            source,
            source_ty,
            target_ty,
        }
        | Rvalue::CoerceUnsized {
            source,
            source_ty,
            target_ty,
        } => {
            substitute_operand(tcx, substs, source);
            *source_ty = tcx.specialize(*source_ty, substs);
            *target_ty = tcx.specialize(*target_ty, substs);
        }
        Rvalue::DynamicCall {
            object_trait_ref,
            receiver,
            args,
            arg_tys,
            ret_ty,
            ..
        } => {
            *object_trait_ref = substitute_trait_ref(tcx, substs, *object_trait_ref);
            substitute_operand(tcx, substs, receiver);
            for argument in args {
                substitute_operand(tcx, substs, argument);
            }
            for ty in arg_tys {
                *ty = tcx.specialize(*ty, substs);
            }
            *ret_ty = tcx.specialize(*ret_ty, substs);
        }
        Rvalue::CallerLocation { result_ty, .. } | Rvalue::ModulePath { result_ty, .. } => {
            *result_ty = tcx.specialize(*result_ty, substs);
        }
        Rvalue::Ref { .. } | Rvalue::Discriminant(_) => {}
        Rvalue::OwnedView { source, ty, .. } | Rvalue::RawView { source, ty, .. } => {
            substitute_operand(tcx, substs, source);
            *ty = tcx.specialize(*ty, substs);
        }
        Rvalue::SliceRef { start, end, ty, .. } | Rvalue::StrView { start, end, ty, .. } => {
            if let Some(start) = start {
                substitute_operand(tcx, substs, start);
            }
            if let Some(end) = end {
                substitute_operand(tcx, substs, end);
            }
            *ty = tcx.specialize(*ty, substs);
        }
        Rvalue::Len { slice } => substitute_operand(tcx, substs, slice),
        Rvalue::TypeInfo {
            ty, arg, result_ty, ..
        } => {
            *ty = tcx.specialize(*ty, substs);
            *result_ty = tcx.specialize(*result_ty, substs);
            if let Some(arg) = arg {
                substitute_operand(tcx, substs, arg);
            }
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            substitute_operand(tcx, substs, lhs);
            substitute_operand(tcx, substs, rhs);
        }
        Rvalue::Unary { operand, .. } => substitute_operand(tcx, substs, operand),
        Rvalue::Intrinsic { receiver, args, .. } => {
            if let IntrinsicReceiver::Value(operand) = receiver {
                substitute_operand(tcx, substs, operand);
            }
            for argument in args {
                substitute_operand(tcx, substs, argument);
            }
        }
        Rvalue::Call { target, args, .. } => {
            *target = substitute_target(tcx, substs, *target);
            for argument in args {
                substitute_operand(tcx, substs, argument);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            substitute_operand(tcx, substs, callee);
            for argument in args {
                substitute_operand(tcx, substs, argument);
            }
        }
        Rvalue::Aggregate { kind, fields } => {
            *kind = match *kind {
                AggregateKind::Struct { adt, args } => AggregateKind::Struct {
                    adt,
                    args: substitute_substs(tcx, substs, args),
                },
                AggregateKind::Variant { adt, variant, args } => AggregateKind::Variant {
                    adt,
                    variant,
                    args: substitute_substs(tcx, substs, args),
                },
                AggregateKind::Union { adt, field, args } => AggregateKind::Union {
                    adt,
                    field,
                    args: substitute_substs(tcx, substs, args),
                },
            };
            for (_, field) in fields {
                substitute_operand(tcx, substs, field);
            }
        }
        Rvalue::Tuple { elements, ty } | Rvalue::Array { elements, ty } => {
            for element in elements {
                substitute_operand(tcx, substs, element);
            }
            *ty = tcx.specialize(*ty, substs);
        }
        Rvalue::Repeat { value, ty, .. } => {
            substitute_operand(tcx, substs, value);
            *ty = tcx.specialize(*ty, substs);
        }
    }
}

fn substitute_trait_ref(
    tcx: &dyn TypeView,
    substs: SubstsId,
    target: seal_ty::TraitRef,
) -> seal_ty::TraitRef {
    seal_ty::TraitRef::new(
        target.trait_def,
        tcx.specialize(target.self_ty, substs),
        substitute_substs(tcx, substs, target.args),
    )
}

fn substitute_target(tcx: &dyn TypeView, substs: SubstsId, target: CallTarget) -> CallTarget {
    match target {
        CallTarget::Direct {
            instance,
            parameters,
        } => CallTarget::Direct {
            instance: Instance::new(instance.def, substitute_substs(tcx, substs, instance.args)),
            parameters,
        },
        CallTarget::TraitMethod {
            instance,
            parameters,
        } => CallTarget::TraitMethod {
            instance: Instance::new(instance.def, substitute_substs(tcx, substs, instance.args)),
            parameters,
        },
        CallTarget::Closure { instance } => CallTarget::Closure {
            instance: Instance::new(instance.def, substitute_substs(tcx, substs, instance.args)),
        },
        CallTarget::FnTrait {
            trait_ref,
            kind,
            parameters,
        } => CallTarget::FnTrait {
            trait_ref: substitute_trait_ref(tcx, substs, trait_ref),
            kind,
            parameters: substitute_substs(tcx, substs, parameters),
        },
        // An external declaration has no type arguments to substitute.
        CallTarget::Extern {
            def,
            parameters,
            variadic,
        } => CallTarget::Extern {
            def,
            parameters,
            variadic,
        },
        // The pointer type names the signature, so it follows the instance.
        CallTarget::FnPtr { ty, receiver } => CallTarget::FnPtr {
            ty: tcx.specialize(ty, substs),
            receiver,
        },
    }
}

/// Rewrites the arguments a constant read carries.
///
/// A definition reference keeps its definition and takes the instance's
/// arguments. A projection keeps its declaration and gains the specialized trait
/// reference: substituting a declaration never selects an implementation, so
/// the reference pair stays symbolic until monomorphization resolves it.
fn substitute_const(tcx: &dyn TypeView, substs: SubstsId, reference: ConstRef) -> ConstRef {
    match reference {
        ConstRef::Def { def, substs: own } => ConstRef::Def {
            def,
            substs: substitute_substs(tcx, substs, own),
        },
        ConstRef::Projection {
            constant,
            trait_ref,
        } => ConstRef::Projection {
            constant,
            trait_ref: seal_ty::TraitRef::new(
                trait_ref.trait_def,
                tcx.specialize(trait_ref.self_ty, substs),
                substitute_substs(tcx, substs, trait_ref.args),
            )
            .with_bindings(trait_ref.bindings),
        },
    }
}

fn substitute_substs(tcx: &dyn TypeView, substs: SubstsId, target: SubstsId) -> SubstsId {
    let arguments: Vec<GenericArg> = tcx
        .substs_args(target)
        .iter()
        .map(|argument| match *argument {
            GenericArg::Type(ty) => GenericArg::Type(tcx.specialize(ty, substs)),
            GenericArg::Const(value) => GenericArg::Const(tcx.substitute_const(value, substs)),
        })
        .collect();
    tcx.generic_substs(&arguments)
}

fn substitute_operand(tcx: &dyn TypeView, substs: SubstsId, operand: &mut Operand) {
    if let Operand::Const(reference) = operand {
        *reference = substitute_const(tcx, substs, *reference);
        return;
    }
    let Operand::Constant(constant) = operand else {
        return;
    };
    match constant {
        Constant::Int { ty, .. }
        | Constant::Float { ty, .. }
        | Constant::Str { ty, .. }
        | Constant::CStr { ty, .. }
        | Constant::FunctionAddr { ty, .. }
        | Constant::ClosureFnPtr { ty, .. } => {
            *ty = tcx.specialize(*ty, substs);
        }
        Constant::ConstParam { param, ty } => {
            let ty = tcx.specialize(*ty, substs);
            match tcx.substitute_const(ConstArg::Param(*param), substs) {
                ConstArg::Value { value, .. } => {
                    *constant = match value {
                        ConstScalar::Bool(value) => Constant::Bool(value),
                        ConstScalar::Char(value) => Constant::Char(value),
                        ConstScalar::Int(value) => Constant::Int { value, ty },
                    };
                }
                ConstArg::Param(param) => {
                    *constant = Constant::ConstParam { param, ty };
                }
                ConstArg::Infer(_) | ConstArg::Error => {
                    *constant = Constant::Int { value: 0, ty };
                }
            }
        }
        Constant::Bool(_) | Constant::Char(_) | Constant::Unit => {}
    }
    match constant {
        Constant::FunctionAddr { instance, .. } | Constant::ClosureFnPtr { instance, .. } => {
            *instance = Instance::new(instance.def, substitute_substs(tcx, substs, instance.args));
        }
        _ => {}
    }
}
