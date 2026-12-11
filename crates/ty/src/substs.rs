//! Substitution of type arguments into structural types.
//!
//! Substitution is deliberately shallow: it rewrites the finite [`TyId`] graph
//! it is given and never expands an aggregate's declaration. This keeps it
//! cheap and total even for recursive types; only instantiated fields are
//! substituted when a query asks for them.

use seal_hash::FxHashSet;

use crate::FnPtrDef;
use crate::ctxt::TyCtxt;
use crate::id::{BindingsId, ParamTyId, SubstsId, TyId};
use crate::kind::TyKind;

/// Replaces every declared parameter in `ty` using `substs`.
pub(crate) fn substitute(ctxt: &TyCtxt, ty: TyId, substs: SubstsId) -> TyId {
    let args = ctxt.substs_args(substs);
    substitute_args(ctxt, ty, &args)
}

fn substitute_args(ctxt: &TyCtxt, ty: TyId, args: &[TyId]) -> TyId {
    match ctxt.kind(ty) {
        TyKind::Param(param) => {
            let data = ctxt.param_data(param);
            let index = data.index as usize;
            args.get(index).copied().unwrap_or_else(|| {
                panic!(
                    "type parameter `{}` has index {index}, but the substitution has {} args",
                    data.name.index(),
                    args.len()
                )
            })
        }
        TyKind::Ref {
            kind,
            region,
            pointee,
        } => {
            let pointee = substitute_args(ctxt, pointee, args);
            ctxt.ref_ty_with_region(kind, region, pointee)
        }
        TyKind::RawPtr { kind, pointee } => {
            let pointee = substitute_args(ctxt, pointee, args);
            ctxt.raw_ptr_ty_with(kind, pointee)
        }
        TyKind::Array { element, length } => {
            let element = substitute_args(ctxt, element, args);
            ctxt.array_ty(element, length)
        }
        TyKind::Slice { element } => {
            let element = substitute_args(ctxt, element, args);
            ctxt.slice_ty(element)
        }
        TyKind::Tuple(tuple) => {
            let elements: Vec<TyId> = ctxt
                .tuple_elements(tuple)
                .into_iter()
                .map(|element| substitute_args(ctxt, element, args))
                .collect();
            ctxt.tuple_ty(&elements)
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            let params: Vec<TyId> = signature
                .params
                .iter()
                .map(|parameter| substitute_args(ctxt, *parameter, args))
                .collect();
            let ret = substitute_args(ctxt, signature.ret, args);
            if params == signature.params && ret == signature.ret {
                return ty;
            }
            ctxt.fn_sig_ty(crate::FnSigDef {
                abi: signature.abi,
                params,
                ret,
                variadic: signature.variadic,
            })
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            let params: Vec<TyId> = definition
                .params
                .iter()
                .map(|parameter| substitute_args(ctxt, *parameter, args))
                .collect();
            let ret = substitute_args(ctxt, definition.ret, args);
            if params == definition.params && ret == definition.ret {
                return ty;
            }
            ctxt.fn_ptr_ty(FnPtrDef {
                params,
                ret,
                is_unsafe: definition.is_unsafe,
            })
        }
        TyKind::Adt {
            adt,
            args: inner,
            regions,
        } => {
            let inner_args = ctxt.substs_args(inner);
            let substituted: Vec<TyId> = inner_args
                .iter()
                .map(|argument| substitute_args(ctxt, *argument, args))
                .collect();
            let inner = if substituted == inner_args {
                inner
            } else {
                ctxt.substs(&substituted)
            };
            ctxt.adt_ty_with_regions(adt, inner, regions)
        }
        TyKind::Dyn {
            trait_def,
            args: inner,
            bindings,
            regions,
            region,
        } => {
            let inner_args = ctxt.substs_args(inner);
            let substituted: Vec<TyId> = inner_args
                .iter()
                .map(|argument| substitute_args(ctxt, *argument, args))
                .collect();
            let substituted_bindings = substitute_bindings(ctxt, bindings, args);
            if substituted == inner_args && substituted_bindings == bindings {
                return ty;
            }
            ctxt.dyn_ty_with_regions(
                trait_def,
                ctxt.substs(&substituted),
                substituted_bindings,
                regions,
                region,
            )
        }
        TyKind::Projection {
            assoc,
            self_ty,
            args: inner,
        } => {
            let substituted_self = substitute_args(ctxt, self_ty, args);
            let inner_args = ctxt.substs_args(inner);
            let substituted: Vec<TyId> = inner_args
                .iter()
                .map(|argument| substitute_args(ctxt, *argument, args))
                .collect();
            if substituted_self == self_ty && substituted == inner_args {
                return ty;
            }
            let inner = if substituted == inner_args {
                inner
            } else {
                ctxt.substs(&substituted)
            };
            ctxt.projection_ty(assoc, substituted_self, inner)
        }
        _ => ty,
    }
}

/// Substitutes parameters into every type one binding list chooses.
fn substitute_bindings(ctxt: &TyCtxt, bindings: BindingsId, args: &[TyId]) -> BindingsId {
    if bindings == BindingsId::EMPTY {
        return bindings;
    }
    let entries = ctxt.bindings_entries(bindings);
    let substituted: Vec<(seal_def::DefId, TyId)> = entries
        .iter()
        .map(|(assoc, ty)| (*assoc, substitute_args(ctxt, *ty, args)))
        .collect();
    if substituted == entries {
        bindings
    } else {
        ctxt.bindings(&substituted)
    }
}

/// Returns the declared parameters that occur in `ty` in first-occurrence order.
pub(crate) fn free_params(ctxt: &TyCtxt, ty: TyId) -> Vec<ParamTyId> {
    let mut seen = FxHashSet::default();
    let mut params = Vec::new();
    collect_free_params(ctxt, ty, &mut seen, &mut params);
    params
}

fn collect_free_params(
    ctxt: &TyCtxt,
    ty: TyId,
    seen: &mut FxHashSet<ParamTyId>,
    params: &mut Vec<ParamTyId>,
) {
    match ctxt.kind(ty) {
        TyKind::Param(param) => {
            if seen.insert(param) {
                params.push(param);
            }
        }
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            collect_free_params(ctxt, pointee, seen, params)
        }
        TyKind::Array { element, .. } | TyKind::Slice { element } => {
            collect_free_params(ctxt, element, seen, params);
        }
        TyKind::Tuple(tuple) => {
            for element in ctxt.tuple_elements(tuple) {
                collect_free_params(ctxt, element, seen, params);
            }
        }
        TyKind::Adt { args, .. } => {
            for argument in ctxt.substs_args(args) {
                collect_free_params(ctxt, argument, seen, params);
            }
        }
        TyKind::Dyn { args, bindings, .. } => {
            for argument in ctxt.substs_args(args) {
                collect_free_params(ctxt, argument, seen, params);
            }
            for (_, ty) in ctxt.bindings_entries(bindings) {
                collect_free_params(ctxt, ty, seen, params);
            }
        }
        TyKind::Projection { self_ty, args, .. } => {
            collect_free_params(ctxt, self_ty, seen, params);
            for argument in ctxt.substs_args(args) {
                collect_free_params(ctxt, argument, seen, params);
            }
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            for parameter in &signature.params {
                collect_free_params(ctxt, *parameter, seen, params);
            }
            collect_free_params(ctxt, signature.ret, seen, params);
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            for parameter in &definition.params {
                collect_free_params(ctxt, *parameter, seen, params);
            }
            collect_free_params(ctxt, definition.ret, seen, params);
        }
        _ => {}
    }
}

/// Returns `true` if `ty` mentions a declared parameter.
pub(crate) fn contains_param(ctxt: &TyCtxt, ty: TyId) -> bool {
    match ctxt.kind(ty) {
        TyKind::Param(_) => true,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            contains_param(ctxt, pointee)
        }
        TyKind::Array { element, .. } | TyKind::Slice { element } => contains_param(ctxt, element),
        TyKind::Tuple(tuple) => ctxt
            .tuple_elements(tuple)
            .into_iter()
            .any(|element| contains_param(ctxt, element)),
        TyKind::Adt { args, .. } => ctxt
            .substs_args(args)
            .into_iter()
            .any(|argument| contains_param(ctxt, argument)),
        TyKind::Dyn { args, bindings, .. } => {
            ctxt.substs_args(args)
                .into_iter()
                .any(|argument| contains_param(ctxt, argument))
                || ctxt
                    .bindings_entries(bindings)
                    .into_iter()
                    .any(|(_, ty)| contains_param(ctxt, ty))
        }
        TyKind::Projection { self_ty, args, .. } => {
            contains_param(ctxt, self_ty)
                || ctxt
                    .substs_args(args)
                    .into_iter()
                    .any(|argument| contains_param(ctxt, argument))
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            signature
                .params
                .iter()
                .any(|parameter| contains_param(ctxt, *parameter))
                || contains_param(ctxt, signature.ret)
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            definition
                .params
                .iter()
                .any(|parameter| contains_param(ctxt, *parameter))
                || contains_param(ctxt, definition.ret)
        }
        _ => false,
    }
}
