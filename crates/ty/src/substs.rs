//! Substitution of generic arguments into structural types.
//!
//! Substitution is deliberately shallow: it rewrites the finite [`TyId`] graph
//! it is given and never expands an aggregate's declaration. This keeps it
//! cheap and total even for recursive types; only instantiated fields are
//! substituted when a query asks for them.

use seal_hash::FxHashSet;

use crate::FnPtrDef;
use crate::const_arg::{ConstArg, GenericArg};
use crate::ctxt::TyCtxt;
use crate::id::{BindingsId, ConstParamId, ParamTyId, SubstsId, TyId};
use crate::kind::TyKind;

/// Replaces every declared parameter in `ty` using `substs`.
pub(crate) fn substitute(ctxt: &TyCtxt, ty: TyId, substs: SubstsId) -> TyId {
    let args = ctxt.substs_args(substs);
    substitute_args(ctxt, ty, &args)
}

fn substitute_args(ctxt: &TyCtxt, ty: TyId, args: &[GenericArg]) -> TyId {
    match ctxt.kind(ty) {
        TyKind::Param(param) => {
            let data = ctxt.param_data(param);
            let index = data.index as usize;
            match args.get(index).copied() {
                Some(GenericArg::Type(replacement)) => replacement,
                Some(GenericArg::Const(_)) => panic!(
                    "type parameter `{}` has index {index}, but the argument there is const",
                    data.name.index()
                ),
                None => panic!(
                    "type parameter `{}` has index {index}, but the substitution has {} args",
                    data.name.index(),
                    args.len()
                ),
            }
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
            let length = substitute_const_arg(ctxt, length, args);
            ctxt.array_ty_with(element, length)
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
            let substituted: Vec<GenericArg> = inner_args
                .iter()
                .map(|argument| substitute_arg(ctxt, *argument, args))
                .collect();
            let inner = if substituted == inner_args {
                inner
            } else {
                ctxt.generic_substs(&substituted)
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
            let substituted: Vec<GenericArg> = inner_args
                .iter()
                .map(|argument| substitute_arg(ctxt, *argument, args))
                .collect();
            let substituted_bindings = substitute_bindings(ctxt, bindings, args);
            if substituted == inner_args && substituted_bindings == bindings {
                return ty;
            }
            ctxt.dyn_ty_with_regions(
                trait_def,
                ctxt.generic_substs(&substituted),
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
            let substituted: Vec<GenericArg> = inner_args
                .iter()
                .map(|argument| substitute_arg(ctxt, *argument, args))
                .collect();
            if substituted_self == self_ty && substituted == inner_args {
                return ty;
            }
            let inner = if substituted == inner_args {
                inner
            } else {
                ctxt.generic_substs(&substituted)
            };
            ctxt.projection_ty(assoc, substituted_self, inner)
        }
        _ => ty,
    }
}

fn substitute_arg(ctxt: &TyCtxt, argument: GenericArg, args: &[GenericArg]) -> GenericArg {
    match argument {
        GenericArg::Type(ty) => GenericArg::Type(substitute_args(ctxt, ty, args)),
        GenericArg::Const(value) => GenericArg::Const(substitute_const_arg(ctxt, value, args)),
    }
}

pub(crate) fn substitute_generic_arg(
    ctxt: &TyCtxt,
    argument: GenericArg,
    substs: SubstsId,
) -> GenericArg {
    let args = ctxt.substs_args(substs);
    substitute_arg(ctxt, argument, &args)
}

pub(crate) fn substitute_const(ctxt: &TyCtxt, argument: ConstArg, substs: SubstsId) -> ConstArg {
    let args = ctxt.substs_args(substs);
    substitute_const_arg(ctxt, argument, &args)
}

fn substitute_const_arg(ctxt: &TyCtxt, argument: ConstArg, args: &[GenericArg]) -> ConstArg {
    match argument {
        ConstArg::Param(param) => {
            let data = ctxt.const_param_data(param);
            let index = data.index as usize;
            match args.get(index).copied() {
                Some(GenericArg::Const(replacement)) => replacement,
                Some(GenericArg::Type(_)) => panic!(
                    "const parameter `{}` has index {index}, but the argument there is a type",
                    data.name.index()
                ),
                None => panic!(
                    "const parameter `{}` has index {index}, but the substitution has {} args",
                    data.name.index(),
                    args.len()
                ),
            }
        }
        ConstArg::Unevaluated {
            def,
            args: captured,
        } => {
            let arguments = ctxt.substs_args(captured);
            let substituted: Vec<GenericArg> = arguments
                .iter()
                .map(|argument| substitute_arg(ctxt, *argument, args))
                .collect();
            let normalized: Vec<GenericArg> = substituted
                .into_iter()
                .map(|argument| match argument {
                    GenericArg::Const(value) => {
                        GenericArg::Const(substitute_const_arg(ctxt, value, args))
                    }
                    other => other,
                })
                .collect();
            let args = ctxt.generic_substs(&normalized);
            if let Some(value) = ctxt.cached_const_eval(def, args) {
                return value;
            }
            ConstArg::Unevaluated { def, args }
        }
        other => other,
    }
}

/// Substitutes parameters into every type one binding list chooses.
fn substitute_bindings(ctxt: &TyCtxt, bindings: BindingsId, args: &[GenericArg]) -> BindingsId {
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

/// Applies `f` to every const argument that occurs in `ty`, rebuilding the
/// structural type only where an argument changed.
pub(crate) fn map_const_args(
    ctxt: &TyCtxt,
    ty: TyId,
    f: &mut dyn FnMut(ConstArg) -> ConstArg,
) -> TyId {
    match ctxt.kind(ty) {
        TyKind::Ref {
            kind,
            region,
            pointee,
        } => {
            let mapped = map_const_args(ctxt, pointee, f);
            if mapped != pointee {
                ctxt.ref_ty_with_region(kind, region, mapped)
            } else {
                ty
            }
        }
        TyKind::RawPtr { kind, pointee } => {
            let mapped = map_const_args(ctxt, pointee, f);
            if mapped != pointee {
                ctxt.raw_ptr_ty_with(kind, mapped)
            } else {
                ty
            }
        }
        TyKind::Array { element, length } => {
            let mapped_element = map_const_args(ctxt, element, f);
            let mapped_length = f(length);
            if mapped_element != element || mapped_length != length {
                ctxt.array_ty_with(mapped_element, mapped_length)
            } else {
                ty
            }
        }
        TyKind::Slice { element } => {
            let mapped = map_const_args(ctxt, element, f);
            if mapped != element {
                ctxt.slice_ty(mapped)
            } else {
                ty
            }
        }
        TyKind::Tuple(tuple) => {
            let elements = ctxt.tuple_elements(tuple);
            let mapped: Vec<TyId> = elements
                .iter()
                .map(|element| map_const_args(ctxt, *element, f))
                .collect();
            if mapped != elements {
                ctxt.tuple_ty(&mapped)
            } else {
                ty
            }
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            let params: Vec<TyId> = signature
                .params
                .iter()
                .map(|parameter| map_const_args(ctxt, *parameter, f))
                .collect();
            let ret = map_const_args(ctxt, signature.ret, f);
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
                .map(|parameter| map_const_args(ctxt, *parameter, f))
                .collect();
            let ret = map_const_args(ctxt, definition.ret, f);
            if params == definition.params && ret == definition.ret {
                return ty;
            }
            ctxt.fn_ptr_ty(FnPtrDef {
                params,
                ret,
                is_unsafe: definition.is_unsafe,
            })
        }
        TyKind::Adt { adt, args, regions } => {
            let mapped = map_substs(ctxt, args, f);
            if mapped != args {
                ctxt.adt_ty_with_regions(adt, mapped, regions)
            } else {
                ty
            }
        }
        TyKind::Dyn {
            trait_def,
            args,
            bindings,
            regions,
            region,
        } => {
            let mapped_args = map_substs(ctxt, args, f);
            let mapped_bindings = map_bindings(ctxt, bindings, f);
            if mapped_args != args || mapped_bindings != bindings {
                ctxt.dyn_ty_with_regions(trait_def, mapped_args, mapped_bindings, regions, region)
            } else {
                ty
            }
        }
        TyKind::Projection {
            assoc,
            self_ty,
            args,
        } => {
            let mapped_self = map_const_args(ctxt, self_ty, f);
            let mapped_args = map_substs(ctxt, args, f);
            if mapped_self != self_ty || mapped_args != args {
                ctxt.projection_ty(assoc, mapped_self, mapped_args)
            } else {
                ty
            }
        }
        _ => ty,
    }
}

fn map_substs(
    ctxt: &TyCtxt,
    substs: SubstsId,
    f: &mut dyn FnMut(ConstArg) -> ConstArg,
) -> SubstsId {
    let arguments = ctxt.substs_args(substs);
    let mapped: Vec<GenericArg> = arguments
        .iter()
        .map(|argument| match *argument {
            GenericArg::Type(ty) => GenericArg::Type(map_const_args(ctxt, ty, f)),
            GenericArg::Const(value) => GenericArg::Const(f(value)),
        })
        .collect();
    if mapped == arguments {
        substs
    } else {
        ctxt.generic_substs(&mapped)
    }
}

fn map_bindings(
    ctxt: &TyCtxt,
    bindings: BindingsId,
    f: &mut dyn FnMut(ConstArg) -> ConstArg,
) -> BindingsId {
    if bindings == BindingsId::EMPTY {
        return bindings;
    }
    let entries = ctxt.bindings_entries(bindings);
    let mapped: Vec<(seal_def::DefId, TyId)> = entries
        .iter()
        .map(|(assoc, ty)| (*assoc, map_const_args(ctxt, *ty, f)))
        .collect();
    if mapped == entries {
        bindings
    } else {
        ctxt.bindings(&mapped)
    }
}

/// Returns the declared type parameters that occur in `ty` in first-occurrence
/// order.
pub(crate) fn free_params(ctxt: &TyCtxt, ty: TyId) -> Vec<ParamTyId> {
    let mut seen = FxHashSet::default();
    let mut params = Vec::new();
    collect_free_params(ctxt, ty, &mut seen, &mut params);
    params
}

/// Returns the declared const parameters that occur in `ty` in
/// first-occurrence order.
pub(crate) fn free_const_params(ctxt: &TyCtxt, ty: TyId) -> Vec<ConstParamId> {
    let mut seen = FxHashSet::default();
    let mut params = Vec::new();
    collect_free_const_params(ctxt, ty, &mut seen, &mut params);
    params
}

/// Returns the declared const parameters that occur in any generic argument
/// of `args`, in first-occurrence order.
pub(crate) fn free_const_params_in_args(ctxt: &TyCtxt, args: SubstsId) -> Vec<ConstParamId> {
    let mut seen = FxHashSet::default();
    let mut params = Vec::new();
    for argument in ctxt.substs_args(args) {
        collect_const_argument(ctxt, argument, &mut seen, &mut params);
    }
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
                if let GenericArg::Type(ty) = argument {
                    collect_free_params(ctxt, ty, seen, params);
                }
            }
        }
        TyKind::Dyn { args, bindings, .. } => {
            for argument in ctxt.substs_args(args) {
                if let GenericArg::Type(ty) = argument {
                    collect_free_params(ctxt, ty, seen, params);
                }
            }
            for (_, ty) in ctxt.bindings_entries(bindings) {
                collect_free_params(ctxt, ty, seen, params);
            }
        }
        TyKind::Projection { self_ty, args, .. } => {
            collect_free_params(ctxt, self_ty, seen, params);
            for argument in ctxt.substs_args(args) {
                if let GenericArg::Type(ty) = argument {
                    collect_free_params(ctxt, ty, seen, params);
                }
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

fn collect_free_const_params(
    ctxt: &TyCtxt,
    ty: TyId,
    seen: &mut FxHashSet<ConstParamId>,
    params: &mut Vec<ConstParamId>,
) {
    match ctxt.kind(ty) {
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            collect_free_const_params(ctxt, pointee, seen, params);
        }
        TyKind::Array { element, length } => {
            collect_const_arg_params(ctxt, length, seen, params);
            collect_free_const_params(ctxt, element, seen, params);
        }
        TyKind::Slice { element } => collect_free_const_params(ctxt, element, seen, params),
        TyKind::Tuple(tuple) => {
            for element in ctxt.tuple_elements(tuple) {
                collect_free_const_params(ctxt, element, seen, params);
            }
        }
        TyKind::Adt { args, .. } => {
            for argument in ctxt.substs_args(args) {
                collect_const_argument(ctxt, argument, seen, params);
            }
        }
        TyKind::Dyn { args, bindings, .. } => {
            for argument in ctxt.substs_args(args) {
                collect_const_argument(ctxt, argument, seen, params);
            }
            for (_, ty) in ctxt.bindings_entries(bindings) {
                collect_free_const_params(ctxt, ty, seen, params);
            }
        }
        TyKind::Projection { self_ty, args, .. } => {
            collect_free_const_params(ctxt, self_ty, seen, params);
            for argument in ctxt.substs_args(args) {
                collect_const_argument(ctxt, argument, seen, params);
            }
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            for parameter in &signature.params {
                collect_free_const_params(ctxt, *parameter, seen, params);
            }
            collect_free_const_params(ctxt, signature.ret, seen, params);
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            for parameter in &definition.params {
                collect_free_const_params(ctxt, *parameter, seen, params);
            }
            collect_free_const_params(ctxt, definition.ret, seen, params);
        }
        _ => {}
    }
}

fn collect_const_argument(
    ctxt: &TyCtxt,
    argument: GenericArg,
    seen: &mut FxHashSet<ConstParamId>,
    params: &mut Vec<ConstParamId>,
) {
    match argument {
        GenericArg::Const(value) => collect_const_arg_params(ctxt, value, seen, params),
        GenericArg::Type(ty) => collect_free_const_params(ctxt, ty, seen, params),
    }
}

fn collect_const_arg_params(
    ctxt: &TyCtxt,
    argument: ConstArg,
    seen: &mut FxHashSet<ConstParamId>,
    params: &mut Vec<ConstParamId>,
) {
    match argument {
        ConstArg::Param(param) => {
            if seen.insert(param) {
                params.push(param);
            }
        }
        ConstArg::Unevaluated { args, .. } => {
            for argument in ctxt.substs_args(args) {
                collect_const_argument(ctxt, argument, seen, params);
            }
        }
        ConstArg::Value { .. } | ConstArg::Hole { .. } | ConstArg::Infer(_) | ConstArg::Error => {}
    }
}

/// Returns whether one const argument still mentions a parameter or another
/// expression that is not concrete.
fn const_contains_param(_ctxt: &TyCtxt, argument: ConstArg) -> bool {
    match argument {
        ConstArg::Param(_)
        | ConstArg::Unevaluated { .. }
        | ConstArg::Hole { .. }
        | ConstArg::Infer(_) => true,
        ConstArg::Value { .. } | ConstArg::Error => false,
    }
}

/// Returns `true` if `ty` mentions a declared generic parameter.
pub(crate) fn contains_param(ctxt: &TyCtxt, ty: TyId) -> bool {
    match ctxt.kind(ty) {
        TyKind::Param(_) => true,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            contains_param(ctxt, pointee)
        }
        TyKind::Array { element, length } => {
            const_contains_param(ctxt, length) || contains_param(ctxt, element)
        }
        TyKind::Slice { element } => contains_param(ctxt, element),
        TyKind::Tuple(tuple) => ctxt
            .tuple_elements(tuple)
            .into_iter()
            .any(|element| contains_param(ctxt, element)),
        TyKind::Adt { args, .. } => ctxt.substs_args(args).into_iter().any(|argument| {
            matches!(argument, GenericArg::Const(value) if const_contains_param(ctxt, value))
                || matches!(argument, GenericArg::Type(ty) if contains_param(ctxt, ty))
        }),
        TyKind::Dyn { args, bindings, .. } => {
            ctxt.substs_args(args).into_iter().any(|argument| {
                matches!(argument, GenericArg::Const(value) if const_contains_param(ctxt, value))
                    || matches!(argument, GenericArg::Type(ty) if contains_param(ctxt, ty))
            }) || ctxt
                .bindings_entries(bindings)
                .into_iter()
                .any(|(_, ty)| contains_param(ctxt, ty))
        }
        TyKind::Projection { self_ty, args, .. } => {
            contains_param(ctxt, self_ty) || ctxt.substs_args(args).into_iter().any(|argument| {
                matches!(argument, GenericArg::Const(value) if const_contains_param(ctxt, value))
                    || matches!(argument, GenericArg::Type(ty) if contains_param(ctxt, ty))
            })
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
