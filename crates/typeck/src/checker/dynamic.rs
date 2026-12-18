//! Dynamic method lookup on trait-object receivers.
//!
//! The receiver's principal trait fixes the vtable. Methods declared by the
//! principal win; otherwise the flattened supertrait graph is searched. The
//! chosen method is recorded with its slot, and no concrete implementation
//! instance is recorded, because dispatch happens at run time.

use seal_error_codes as codes;
use seal_hir::{ExprKind, HirExprId, MethodGenericArgs, ReceiverKind};
use seal_layout::VtableLayout;
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{RefKind, TraitMethodDef, TraitRef, TyId, TyKind};

use super::Checker;
use super::flow::Flow;
use super::guard::GuardViolation;
use super::method::trait_receiver_kind;
use crate::results::{DerefStep, MethodKind, ReceiverAdjust, ReceiverForm, ResolvedMethod};

/// One method call whose receiver may be a trait object.
pub(super) struct DynamicCall<'a> {
    pub(super) expr: HirExprId,
    pub(super) receiver: HirExprId,
    pub(super) receiver_ty: TyId,
    pub(super) name: Symbol,
    pub(super) name_span: Span,
    pub(super) generic_args: Option<MethodGenericArgs>,
    pub(super) args: &'a [HirExprId],
    pub(super) span: Span,
    pub(super) expected: Option<TyId>,
}

/// How the receiver reaches its trait object.
#[derive(Clone, Copy)]
struct DynamicReceiver {
    /// The `dyn Trait` type the receiver points at or names.
    object: TyId,
    /// The principal trait reference used to select the vtable.
    object_trait_ref: TraitRef,
    /// How the source pointer permits access.
    source_kind: RefKind,
    /// Whether the receiver is a dyn place behind an explicit dereference,
    /// rather than a pointer value.
    from_place: bool,
}

impl Checker<'_> {
    /// Handles a method call on a trait object.
    ///
    /// Returns `None` when the receiver is not a trait object, so ordinary
    /// method lookup continues.
    pub(super) fn check_dynamic_method_call(
        &mut self,
        call: DynamicCall<'_>,
        flow: &mut Flow,
    ) -> Option<TyId> {
        let receiver = self.dynamic_receiver(call.receiver, call.receiver_ty)?;
        Some(self.check_dynamic_call(call, receiver, &[], flow))
    }

    /// Finishes a dynamic call whose trait object was reached through an
    /// autoderef chain. The final `Deref`/`DerefMut` step supplies the vtable
    /// pointer's access kind.
    pub(super) fn check_chained_dynamic_method_call(
        &mut self,
        call: DynamicCall<'_>,
        object: TyId,
        chain: Vec<DerefStep>,
        flow: &mut Flow,
    ) -> Option<TyId> {
        let receiver = self.dynamic_receiver_for_object(object, &chain)?;
        Some(self.check_dynamic_call(call, receiver, &chain, flow))
    }

    /// Returns whether the dynamic method needs an exclusive receiver, so the
    /// caller can rebuild a shared autoderef chain through `DerefMut`.
    pub(super) fn dynamic_method_requires_exclusive(
        &mut self,
        object: TyId,
        name: Symbol,
        name_span: Span,
    ) -> Option<bool> {
        let receiver = self.dynamic_receiver_for_object(object, &[])?;
        let (_, method) = self.dynamic_method_target(receiver, name, name_span)?;
        let declared = method.receiver.map(trait_receiver_kind)?;
        Some(declared == ReceiverKind::Exclusive)
    }

    /// Builds the dynamic receiver view for an already-known trait object.
    fn dynamic_receiver_for_object(
        &self,
        object: TyId,
        chain: &[DerefStep],
    ) -> Option<DynamicReceiver> {
        let tcx = self.hir.ty_ctxt();
        let (trait_def, args) = tcx.dyn_parts(object)?;
        let source_kind = chain
            .iter()
            .rev()
            .find_map(|step| match step {
                DerefStep::Ref { kind } => Some(*kind),
                DerefStep::Protocol(call) => {
                    tcx.ref_parts(call.method.ret_ty).map(|(kind, _)| kind)
                }
            })
            .unwrap_or(RefKind::Shared);
        Some(DynamicReceiver {
            object,
            object_trait_ref: TraitRef::new(trait_def, object, args),
            source_kind,
            from_place: true,
        })
    }

    /// Recognizes `*dyn Trait`, `*mut dyn Trait`, and an explicit `*pointer`
    /// dyn place.
    fn dynamic_receiver(&self, receiver: HirExprId, receiver_ty: TyId) -> Option<DynamicReceiver> {
        let tcx = self.hir.ty_ctxt();
        if let Some((kind, pointee)) = tcx.ref_parts(receiver_ty)
            && matches!(tcx.kind(pointee), TyKind::Dyn { .. })
        {
            let (trait_def, args) = tcx.dyn_parts(pointee)?;
            return Some(DynamicReceiver {
                object: pointee,
                object_trait_ref: TraitRef::new(trait_def, pointee, args),
                source_kind: kind,
                from_place: false,
            });
        }

        if !matches!(tcx.kind(receiver_ty), TyKind::Dyn { .. }) {
            return None;
        }
        let ExprKind::Deref { operand: pointer } = self.body().expr(receiver).kind else {
            return None;
        };
        let pointer_ty = self.results.expr_ty(self.body(), pointer)?;
        let (kind, pointee) = tcx.ref_parts(pointer_ty)?;
        if pointee != receiver_ty {
            return None;
        }
        let (trait_def, args) = tcx.dyn_parts(receiver_ty)?;
        Some(DynamicReceiver {
            object: receiver_ty,
            object_trait_ref: TraitRef::new(trait_def, receiver_ty, args),
            source_kind: kind,
            from_place: true,
        })
    }

    fn check_dynamic_call(
        &mut self,
        call: DynamicCall<'_>,
        receiver: DynamicReceiver,
        chain: &[DerefStep],
        flow: &mut Flow,
    ) -> TyId {
        let DynamicCall {
            expr,
            receiver: receiver_expr,
            name,
            name_span,
            generic_args,
            args,
            span,
            expected,
            ..
        } = call;

        let Some((declaring_trait, method)) = self.dynamic_method_target(receiver, name, name_span)
        else {
            self.infer_arguments(args, flow);
            return self.error_ty();
        };
        self.warn_deprecated(method.def, name_span);
        self.require_unsafe_call(span, method.is_unsafe, method.name);
        let Some(declared_receiver) = method.receiver else {
            self.report_associated_as_method(receiver.object, name, name_span);
            self.infer_arguments(args, flow);
            return self.error_ty();
        };
        let declared = trait_receiver_kind(declared_receiver);
        if declared == ReceiverKind::Value {
            // Object safety already rejected this declaration at the `dyn` use.
            self.infer_arguments(args, flow);
            return self.error_ty();
        }
        if !method.generics.params.is_empty() {
            // Generic methods are not dyn-compatible; HIR reported E2065 at the
            // `dyn` use, so do not add a cascading type error.
            self.infer_arguments(args, flow);
            return self.error_ty();
        }

        let Some(adjust) =
            self.dynamic_receiver_adjustment(receiver_expr, receiver, declared, name, name_span)
        else {
            self.infer_arguments(args, flow);
            return self.error_ty();
        };
        if declared == ReceiverKind::Exclusive
            && let Some(place) = self.results.place(self.body(), receiver_expr).cloned()
            && self.guard_binding_place(Some(&place)).is_some()
        {
            self.report_guard_violation(span, &place, place.ty, GuardViolation::MutableBorrow);
        }

        let explicit =
            self.method_type_arguments(generic_args.as_ref(), &method.generics.params, span);
        let Some(instantiated) =
            self.instantiate_trait_method(declaring_trait, &method, explicit.as_deref(), expected)
        else {
            self.infer_arguments(args, flow);
            return self.error_ty();
        };
        if instantiated.params.len() != args.len() {
            self.error(
                codes::E3028,
                span,
                format!(
                    "method `{}` takes {} argument(s) but {} were supplied",
                    self.interner.resolve(method.name),
                    instantiated.params.len(),
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter after the receiver")
            .emit();
        }
        for (index, arg) in args.iter().enumerate() {
            match instantiated.params.get(index) {
                Some(expected) => {
                    self.check_expr_against(*arg, *expected, flow);
                }
                None => {
                    self.infer_expr(*arg, None, flow);
                }
            }
        }
        let Some(args_ty) = self.finish_arguments(&instantiated.generics, &instantiated.args, span)
        else {
            return self.error_ty();
        };
        let _substs = self.hir.ty_ctxt().generic_substs(&args_ty);
        // The instantiated signature is already normalized against the object's
        // bindings, so a method declared as `-> Self::Name` records the type the
        // object promises. Re-substituting the raw declaration here would record
        // the projection and make the virtual call disagree with its own vtable.
        let arg_tys: Vec<TyId> = instantiated.params.clone();
        let ret_ty = instantiated.ret;

        let slot = match VtableLayout::new(self.hir.ty_ctxt(), receiver.object_trait_ref)
            .ok()
            .and_then(|layout| layout.slot_of(method.def))
        {
            Some(slot) => slot,
            None => {
                self.error(
                    codes::E3047,
                    span,
                    format!(
                        "method `{}` has no slot in the trait-object vtable",
                        self.interner.resolve(method.name)
                    ),
                )
                .help("this is an internal vtable inconsistency; report the program that triggered it")
                .emit();
                return self.error_ty();
            }
        };

        if !self.is_error(ret_ty) {
            self.record_method(
                expr,
                ResolvedMethod {
                    kind: MethodKind::Dynamic {
                        object_trait_ref: receiver.object_trait_ref,
                        method: method.def,
                        slot,
                        receiver: declared,
                    },
                    receiver_adjust: adjust,
                    receiver_ty: receiver.object,
                    receiver_form: ReceiverForm::Place,
                    receiver_chain: chain.to_vec(),
                    receiver_derefs: 0,
                    array_to_slice: false,
                    arg_tys,
                    ret_ty,
                },
            );
        }
        ret_ty
    }

    /// Selects the dispatched method from the principal and its supertraits.
    fn dynamic_method_target(
        &mut self,
        receiver: DynamicReceiver,
        name: Symbol,
        name_span: Span,
    ) -> Option<(TraitRef, TraitMethodDef)> {
        let refs = self.hir.ty_ctxt().dyn_trait_refs(receiver.object);
        let mut candidates: Vec<(TraitRef, TraitMethodDef)> = Vec::new();
        let mut gated: Option<(TraitRef, TraitMethodDef)> = None;
        for (position, trait_ref) in refs.iter().copied().enumerate() {
            let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
                continue;
            };
            let Some(method) = definition.method(name) else {
                continue;
            };
            if self
                .hir
                .ty_ctxt()
                .method_requires_sized_self(trait_ref.trait_def, method.def)
            {
                if gated.is_none() {
                    gated = Some((trait_ref, method.clone()));
                }
                continue;
            }
            if position == 0 {
                candidates.clear();
                candidates.push((trait_ref, method.clone()));
                break;
            }
            if !candidates
                .iter()
                .any(|(_, candidate)| candidate.def == method.def)
            {
                candidates.push((trait_ref, method.clone()));
            }
        }

        match candidates.len() {
            0 => {
                if let Some((trait_ref, method)) = gated {
                    self.report_sized_method(trait_ref.trait_def, method.name, name_span);
                } else {
                    self.report_missing_method(receiver.object, name, name_span);
                }
                None
            }
            1 => candidates.pop(),
            _ => {
                let traits: Vec<seal_def::DefId> = candidates
                    .iter()
                    .map(|(trait_ref, _)| trait_ref.trait_def)
                    .collect();
                self.report_ambiguous_trait_method(receiver.object, name, name_span, &traits);
                None
            }
        }
    }

    /// Chooses how the receiver reaches the vtable-dispatched method.
    fn dynamic_receiver_adjustment(
        &mut self,
        receiver_expr: HirExprId,
        receiver: DynamicReceiver,
        declared: ReceiverKind,
        name: Symbol,
        name_span: Span,
    ) -> Option<ReceiverAdjust> {
        let adjust = match (receiver.from_place, receiver.source_kind, declared) {
            (false, RefKind::Shared, ReceiverKind::Shared) => ReceiverAdjust::None,
            (false, RefKind::Exclusive, ReceiverKind::Exclusive) => ReceiverAdjust::None,
            (false, RefKind::Exclusive, ReceiverKind::Shared) => ReceiverAdjust::SharedReborrow,
            (false, RefKind::Shared, ReceiverKind::Exclusive) => {
                self.report_shared_exclusive_dispatch(receiver_expr, name, name_span);
                return None;
            }
            (true, _, ReceiverKind::Shared) => ReceiverAdjust::SharedBorrow,
            (true, RefKind::Exclusive, ReceiverKind::Exclusive) => ReceiverAdjust::ExclusiveBorrow,
            (true, RefKind::Shared, ReceiverKind::Exclusive) => {
                self.report_shared_exclusive_dispatch(receiver_expr, name, name_span);
                return None;
            }
            (_, _, ReceiverKind::Value) => return None,
        };
        Some(adjust)
    }

    fn report_sized_method(&self, trait_def: seal_def::DefId, name: Symbol, name_span: Span) {
        let trait_name = self.hir.definitions().name(trait_def);
        let trait_name = self.interner.resolve(trait_name);
        let method_name = self.interner.resolve(name);
        self.error(
            codes::E3027,
            name_span,
            format!(
                "method `{trait_name}::{method_name}` requires `Self: Sized` and cannot be called through a trait object"
            ),
        )
        .help(
            "call it on a concrete type, or use one of the trait's dynamically dispatchable methods",
        )
        .emit();
    }

    fn report_shared_exclusive_dispatch(&self, receiver: HirExprId, name: Symbol, name_span: Span) {
        self.error(
            codes::E3029,
            name_span,
            format!(
                "method `{}` needs exclusive access through the trait object",
                self.interner.resolve(name)
            ),
        )
        .secondary(self.body().expr(receiver).span, "shared trait object")
        .help("use a `*mut dyn Trait` receiver to call a method that takes `*mut Self`")
        .emit();
    }

    fn infer_arguments(&mut self, args: &[HirExprId], flow: &mut Flow) {
        for arg in args {
            self.infer_expr(*arg, None, flow);
        }
    }
}
