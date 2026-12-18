//! Intrinsic method resolution.
//!
//! Lookup is deliberately explicit: the receiver's reference layers are peeled
//! until a scalar, array, or slice reference is found, then the catalog chooses
//! one entry. The resolved call records every dereference and the way the
//! receiver reaches MIR, so later phases never repeat inference.

use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_hir::{HirExprId, MethodGenericArg, MethodGenericArgs, ReceiverKind};
use seal_methods::{
    IntrinsicOp, MethodDef, MethodId, MethodOwner, ParamKind, PrimitiveShape, ReceiverMode,
    ReturnKind,
};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{ConstArg, ConstParamId, FloatTy, IntTy, RefKind, TyId, TyKind, UintTy};

use super::Checker;
use super::PlaceMode;
use super::deref::MAX_AUTODEREF_STEPS;
use super::dynamic::DynamicCall;
use super::flow::Flow;
use super::guard::GuardViolation;
use super::projection;
use super::raw_contract;
use crate::results::{
    DerefStep, MethodKind, ReceiverAdjust, ReceiverForm, ResolvedMethod, ResolvedPlace,
};

/// The checked pieces of one `receiver.name(arguments)` expression.
pub(super) struct MethodCall<'a> {
    pub(super) expr: HirExprId,
    pub(super) receiver: HirExprId,
    pub(super) name: Symbol,
    pub(super) name_span: Span,
    pub(super) generic_args: Option<MethodGenericArgs>,
    pub(super) args: &'a [HirExprId],
    pub(super) trait_ref: Option<seal_ty::TraitRef>,
    pub(super) span: Span,
}

impl Checker<'_> {
    pub(super) fn check_method_call(
        &mut self,
        call: MethodCall<'_>,
        expected: Option<TyId>,
        flow: &mut Flow,
    ) -> TyId {
        let MethodCall {
            expr,
            receiver,
            name,
            name_span,
            generic_args,
            args,
            trait_ref: qualified,
            span,
        } = call;
        // A receiver is a place: the resolved receiver decides whether it is
        // moved or borrowed, so typing it must not read a non-`Copy` pointee.
        let mut receiver_ty = self.infer_expr_mode(receiver, None, flow, PlaceMode::Borrow);
        let mut receiver_place = self.results.place(self.body(), receiver).cloned();

        let callable_ty = self.resolve_deep(receiver_ty);
        let is_closure = self.closure_of_ty(callable_ty).is_some();
        let has_fn_bound = !self.fn_trait_bounds_of_ty(callable_ty).is_empty();
        if (is_closure || has_fn_bound) && self.is_function_trait_method(name) {
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            let name = self.interner.resolve(name).to_owned();
            let subject = if is_closure {
                "a closure"
            } else {
                "a value with a function-trait bound"
            };
            self.error(
                codes::E3096,
                name_span,
                format!("{subject} is not called through the method `{name}`"),
            )
            .help("write `f(...)` instead of `f.call(...)`")
            .emit();
            return self.error_ty();
        }

        if let Some(ty) = self.check_dynamic_method_call(
            DynamicCall {
                expr,
                receiver,
                receiver_ty,
                name,
                name_span,
                generic_args: generic_args.clone(),
                args,
                span,
                expected,
            },
            flow,
        ) {
            return ty;
        }

        let target = match self.user_method_target(receiver_ty, name, name_span, qualified) {
            UserLookup::NotAStruct | UserLookup::Missing => None,
            UserLookup::Rejected => {
                for arg in args {
                    self.infer_expr(*arg, None, flow);
                }
                return self.error_ty();
            }
            UserLookup::Method(target) => Some(target),
        };
        if let Some(target) = target {
            if user_method_receiver(&target) == Some(ReceiverKind::Exclusive)
                && receiver_place.as_ref().is_some_and(needs_exclusive_reindex)
            {
                receiver_ty =
                    self.infer_expr_mode(receiver, None, flow, PlaceMode::BorrowExclusive);
                receiver_place = self.results.place(self.body(), receiver).cloned();
            }
            return self.check_user_method(
                UserCall {
                    expr,
                    receiver,
                    receiver_ty,
                    receiver_place,
                    receiver_chain: Vec::new(),
                    target,
                    name,
                    name_span,
                    generic_args,
                    args,
                    qualified: qualified.is_some(),
                    span,
                    expected,
                },
                flow,
            );
        }

        // A qualified lookup names one trait and never falls back to an
        // intrinsic or to autoderef: the written type and trait are the whole
        // receiver contract.
        if qualified.is_some() {
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            self.report_missing_qualified_method(receiver_ty, qualified, name, name_span);
            return self.error_ty();
        }

        if self.intrinsic_exists(receiver_ty, name) {
            let Some(resolution) = self.resolve_method(
                receiver,
                receiver_ty,
                receiver_place.as_ref(),
                name,
                name_span,
                receiver_ty,
            ) else {
                for arg in args {
                    self.infer_expr(*arg, None, flow);
                }
                return self.error_ty();
            };
            return self.finish_intrinsic_method(
                expr,
                receiver,
                receiver_place,
                resolution,
                Vec::new(),
                args,
                span,
                flow,
            );
        }

        if let Some(selection) = self.select_with_autoderef(
            receiver,
            receiver_ty,
            receiver_place.as_ref(),
            name,
            name_span,
            span,
        ) {
            return match selection {
                MethodSelection::User {
                    target,
                    chain,
                    receiver_ty,
                } => self.check_user_method(
                    UserCall {
                        expr,
                        receiver,
                        receiver_ty,
                        receiver_place,
                        receiver_chain: chain,
                        target,
                        name,
                        name_span,
                        generic_args,
                        args,
                        qualified: false,
                        span,
                        expected,
                    },
                    flow,
                ),
                MethodSelection::Intrinsic { resolution, chain } => self.finish_intrinsic_method(
                    expr,
                    receiver,
                    receiver_place,
                    resolution,
                    chain,
                    args,
                    span,
                    flow,
                ),
                MethodSelection::Dynamic { object, chain } => {
                    let call = DynamicCall {
                        expr,
                        receiver,
                        receiver_ty,
                        name,
                        name_span,
                        generic_args,
                        args,
                        span,
                        expected,
                    };
                    match self.check_chained_dynamic_method_call(call, object, chain, flow) {
                        Some(ty) => ty,
                        None => {
                            for arg in args {
                                self.infer_expr(*arg, None, flow);
                            }
                            self.error_ty()
                        }
                    }
                }
            };
        }

        for arg in args {
            self.infer_expr(*arg, None, flow);
        }
        self.report_missing_method(receiver_ty, name, name_span);
        self.error_ty()
    }

    /// Looks through `Deref` targets when ordinary lookup and the intrinsic
    /// catalog both fail at the receiver's own type.
    ///
    /// The shared chain is built first. If the selected method needs an
    /// exclusive receiver, [`Self::rebuild_exclusive_chain`] repeats the same
    /// steps through `DerefMut`; no mixed chain is recorded.
    fn select_with_autoderef(
        &mut self,
        receiver: HirExprId,
        receiver_ty: TyId,
        receiver_place: Option<&ResolvedPlace>,
        name: Symbol,
        name_span: Span,
        span: Span,
    ) -> Option<MethodSelection> {
        let mut current = receiver_ty;
        let mut chain = Vec::new();
        let mut seen = vec![self.resolve_deep(receiver_ty)];
        loop {
            match self.user_method_target(current, name, name_span, None) {
                UserLookup::Method(target) => {
                    if user_method_receiver(&target) == Some(ReceiverKind::Exclusive)
                        && !chain.is_empty()
                    {
                        chain = self.rebuild_exclusive_chain(
                            receiver_ty,
                            receiver,
                            &chain,
                            name,
                            name_span,
                            span,
                        )?;
                    }
                    return Some(MethodSelection::User {
                        target,
                        chain,
                        receiver_ty: current,
                    });
                }
                UserLookup::Rejected => return None,
                UserLookup::NotAStruct | UserLookup::Missing => {}
            }

            if self.intrinsic_exists(current, name) {
                let resolution = self.resolve_method(
                    receiver,
                    current,
                    receiver_place,
                    name,
                    name_span,
                    receiver_ty,
                )?;
                if resolution.def.receiver == ReceiverMode::Exclusive && !chain.is_empty() {
                    chain = self.rebuild_exclusive_chain(
                        receiver_ty,
                        receiver,
                        &chain,
                        name,
                        name_span,
                        span,
                    )?;
                }
                return Some(MethodSelection::Intrinsic { resolution, chain });
            }

            if matches!(self.hir.ty_ctxt().kind(current), TyKind::Dyn { .. }) {
                let exclusive = self.dynamic_method_requires_exclusive(current, name, name_span)?;
                if exclusive && !chain.is_empty() {
                    chain = self.rebuild_exclusive_chain(
                        receiver_ty,
                        receiver,
                        &chain,
                        name,
                        name_span,
                        span,
                    )?;
                }
                return Some(MethodSelection::Dynamic {
                    object: current,
                    chain,
                });
            }

            if chain.len() >= MAX_AUTODEREF_STEPS {
                self.report_autoderef_limit(receiver_ty, &chain, name, span);
                return None;
            }

            if let TyKind::Ref { kind, pointee, .. } = self.hir.ty_ctxt().kind(current) {
                if seen.contains(&pointee) {
                    self.report_autoderef_cycle(receiver_ty, &chain, name, span);
                    return None;
                }
                seen.push(pointee);
                chain.push(DerefStep::Ref { kind });
                current = pointee;
                continue;
            }

            match self.resolve_deref(current, false, span) {
                super::deref::DerefResolution::Found(resolved) => {
                    if seen.contains(&resolved.target) {
                        self.report_autoderef_cycle(receiver_ty, &chain, name, span);
                        return None;
                    }
                    seen.push(resolved.target);
                    chain.push(DerefStep::Protocol(resolved.call));
                    current = resolved.target;
                }
                super::deref::DerefResolution::Missing | super::deref::DerefResolution::Failed => {
                    self.report_missing_method(receiver_ty, name, name_span);
                    return None;
                }
            }
        }
    }

    /// Repeats the shared receiver chain through `DerefMut` for an exclusive
    /// method. A missing step is `E3133`; a shared reference layer cannot be
    /// made writable and is reported as an ordinary mutable-borrow error.
    fn rebuild_exclusive_chain(
        &mut self,
        receiver_ty: TyId,
        receiver: HirExprId,
        shared: &[DerefStep],
        name: Symbol,
        name_span: Span,
        span: Span,
    ) -> Option<Vec<DerefStep>> {
        let mut current = receiver_ty;
        let mut chain = Vec::with_capacity(shared.len());
        let mut seen = vec![self.resolve_deep(current)];
        for step in shared {
            match step {
                DerefStep::Ref { kind } => {
                    if !kind.is_exclusive() {
                        self.report_mutable_borrow(receiver);
                        return None;
                    }
                    let TyKind::Ref { pointee, .. } = self.hir.ty_ctxt().kind(current) else {
                        return None;
                    };
                    if seen.contains(&pointee) {
                        self.report_autoderef_cycle(receiver_ty, &chain, name, span);
                        return None;
                    }
                    seen.push(pointee);
                    chain.push(DerefStep::Ref {
                        kind: RefKind::Exclusive,
                    });
                    current = pointee;
                }
                DerefStep::Protocol(_) => match self.resolve_deref(current, true, span) {
                    super::deref::DerefResolution::Found(resolved) => {
                        if seen.contains(&resolved.target) {
                            self.report_autoderef_cycle(receiver_ty, &chain, name, span);
                            return None;
                        }
                        seen.push(resolved.target);
                        chain.push(DerefStep::Protocol(resolved.call));
                        current = resolved.target;
                    }
                    super::deref::DerefResolution::Missing => {
                        self.report_exclusive_autoderef(name, current, name_span);
                        return None;
                    }
                    super::deref::DerefResolution::Failed => return None,
                },
            }
        }
        Some(chain)
    }

    /// Reports a by-value method receiver reached through autoderef.
    fn report_move_out_of_autoderef(&self, ty: TyId, span: Span) {
        self.error(
            codes::E3134,
            span,
            format!(
                "cannot move a value of type `{}` out of a dereference",
                self.ty_text(ty)
            ),
        )
        .help("borrow the receiver through `Deref`, or call a method that takes a reference")
        .emit();
    }

    /// Reports a missing `DerefMut` step in an exclusive receiver chain.
    fn report_exclusive_autoderef(&self, name: Symbol, ty: TyId, span: Span) {
        self.error(
            codes::E3133,
            span,
            format!(
                "method `{}` needs exclusive access through `{}`, which does not implement `DerefMut`",
                self.interner.resolve(name),
                self.ty_text(ty)
            ),
        )
        .help("implement `DerefMut` for the receiver type, or call a shared method")
        .emit();
    }

    fn report_autoderef_cycle(
        &self,
        receiver_ty: TyId,
        chain: &[DerefStep],
        name: Symbol,
        span: Span,
    ) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` does not terminate while looking for `{}`",
                self.deref_chain_text(receiver_ty, chain),
                self.interner.resolve(name)
            ),
        )
        .help(
            "make `Target` reach a different type, or dereference explicitly at the intended step",
        )
        .emit();
    }

    fn report_autoderef_limit(
        &self,
        receiver_ty: TyId,
        chain: &[DerefStep],
        name: Symbol,
        span: Span,
    ) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` exceeds {} steps while looking for `{}`",
                self.deref_chain_text(receiver_ty, chain),
                MAX_AUTODEREF_STEPS,
                self.interner.resolve(name)
            ),
        )
        .help("make `Target` reach the final type in fewer steps, or dereference explicitly")
        .emit();
    }

    /// Returns whether the intrinsic catalog has a method with this name on
    /// the receiver type or one of its reference pointees.
    fn intrinsic_exists(&self, receiver_ty: TyId, name: Symbol) -> bool {
        let mut ty = receiver_ty;
        let method_name = self.interner.resolve(name);
        loop {
            match self.hir.ty_ctxt().kind(ty) {
                TyKind::Ref { pointee, .. } => {
                    if matches!(self.hir.ty_ctxt().kind(pointee), TyKind::Slice { .. }) {
                        let shape = PrimitiveShape::new(MethodOwner::Slice, 0, false);
                        return seal_methods::find_for(MethodOwner::Slice, method_name, shape)
                            .is_some();
                    }
                    ty = pointee;
                }
                TyKind::Int(_) => {
                    let shape = self.method_shape(MethodOwner::Int, ty);
                    return seal_methods::find_for(MethodOwner::Int, method_name, shape).is_some();
                }
                TyKind::Uint(_) => {
                    let shape = self.method_shape(MethodOwner::Uint, ty);
                    return seal_methods::find_for(MethodOwner::Uint, method_name, shape).is_some();
                }
                TyKind::Float(_) => {
                    let shape = self.method_shape(MethodOwner::Float, ty);
                    return seal_methods::find_for(MethodOwner::Float, method_name, shape)
                        .is_some();
                }
                TyKind::Bool => {
                    let shape = PrimitiveShape::new(MethodOwner::Bool, 0, false);
                    return seal_methods::find_for(MethodOwner::Bool, method_name, shape).is_some();
                }
                TyKind::Char => {
                    let shape = PrimitiveShape::new(MethodOwner::Char, 0, false);
                    return seal_methods::find_for(MethodOwner::Char, method_name, shape).is_some();
                }
                TyKind::Array { .. } => {
                    let array_shape = PrimitiveShape::new(MethodOwner::Array, 0, false);
                    let slice_shape = PrimitiveShape::new(MethodOwner::Slice, 0, false);
                    return seal_methods::find_for(MethodOwner::Array, method_name, array_shape)
                        .is_some()
                        || seal_methods::find_for(MethodOwner::Slice, method_name, slice_shape)
                            .is_some();
                }
                TyKind::Slice { .. } => {
                    let shape = PrimitiveShape::new(MethodOwner::Slice, 0, false);
                    return seal_methods::find_for(MethodOwner::Slice, method_name, shape)
                        .is_some();
                }
                TyKind::Str => {
                    let shape = PrimitiveShape::new(MethodOwner::Str, 0, false);
                    return seal_methods::find_for(MethodOwner::Str, method_name, shape).is_some();
                }
                TyKind::RawPtr { .. } => {
                    let shape = PrimitiveShape::new(MethodOwner::RawPtr, 0, false);
                    return seal_methods::find_for(MethodOwner::RawPtr, method_name, shape)
                        .is_some();
                }
                _ => return false,
            }
        }
    }

    /// Returns the catalog shape of a receiver for domain checks.
    pub(super) fn method_shape(&self, owner: MethodOwner, ty: TyId) -> PrimitiveShape {
        let pointer_sized = matches!(
            self.hir.ty_ctxt().kind(ty),
            TyKind::Int(IntTy::Isize) | TyKind::Uint(UintTy::Usize)
        );
        let bits = match self.hir.ty_ctxt().kind(ty) {
            TyKind::Float(FloatTy::F32) => 32,
            TyKind::Float(FloatTy::F64) => 64,
            _ => self.integer_bits(ty).unwrap_or(0),
        };
        PrimitiveShape::new(owner, bits, pointer_sized)
    }

    /// Finishes an intrinsic call after lookup, with an optional autoderef
    /// chain before the intrinsic receiver adjustment.
    #[allow(clippy::too_many_arguments)]
    fn finish_intrinsic_method(
        &mut self,
        expr: HirExprId,
        receiver: HirExprId,
        receiver_place: Option<ResolvedPlace>,
        resolution: Resolution,
        receiver_chain: Vec<DerefStep>,
        args: &[HirExprId],
        span: Span,
        flow: &mut Flow,
    ) -> TyId {
        if resolution.def.receiver == ReceiverMode::Exclusive
            && receiver_place.as_ref().is_some_and(needs_exclusive_reindex)
            && receiver_chain.is_empty()
        {
            let _ = self.infer_expr_mode(receiver, None, flow, PlaceMode::BorrowExclusive);
        }

        let guard_receiver = self.guard_binding_place(receiver_place.as_ref()).is_some();
        if resolution.def.receiver == ReceiverMode::Value && !self.is_copy(resolution.receiver_ty) {
            if guard_receiver {
                if let Some(place) = receiver_place.as_ref() {
                    self.report_guard_consume(span, place);
                }
            } else if receiver_chain
                .iter()
                .any(|step| matches!(step, DerefStep::Protocol(_)))
            {
                self.report_move_out_of_autoderef(
                    resolution.receiver_ty,
                    self.body().expr(receiver).span,
                );
            } else if receiver_place
                .as_ref()
                .is_some_and(|place| place.contains_deref())
            {
                self.report_move_out_of_reference(
                    resolution.receiver_ty,
                    self.body().expr(receiver).span,
                );
            }
        }

        if resolution.def.receiver == ReceiverMode::Exclusive && guard_receiver {
            if let Some(place) = receiver_place.as_ref() {
                self.report_guard_violation(span, place, place.ty, GuardViolation::MutableBorrow);
            }
        } else if resolution.def.receiver == ReceiverMode::Exclusive
            && !self.receiver_is_writable_with_chain(
                receiver_place.as_ref(),
                &resolution,
                &receiver_chain,
            )
        {
            self.error(
                codes::E3029,
                self.body().expr(receiver).span,
                format!(
                    "method `{}` needs to modify its receiver",
                    resolution.def.name
                ),
            )
            .help("borrow the receiver exclusively or declare the binding with `let mut`")
            .emit();
        }

        if resolution.def.requires_copy_element && !self.is_copy(resolution.element_ty) {
            self.error(
                codes::E3030,
                span,
                format!(
                    "method `fill` needs a `Copy` element, but `{}` is not `Copy`",
                    self.ty_text(resolution.element_ty)
                ),
            )
            .help("copy the value into each element explicitly, or use a `Copy` element type")
            .emit();
        }

        if resolution.def.params.len() != args.len() {
            self.error(
                codes::E3028,
                span,
                format!(
                    "method `{}` takes {} argument(s) but {} were supplied",
                    resolution.def.name,
                    resolution.def.params.len(),
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter")
            .emit();
        }

        let mut arg_tys = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            match resolution.def.params.get(index) {
                Some(kind) => {
                    let expected = self.param_ty(*kind, &resolution);
                    self.check_expr(*arg, expected, flow);
                    arg_tys.push(expected);
                }
                None => {
                    self.infer_expr(*arg, None, flow);
                }
            }
        }

        let ret_ty = self.return_ty(&resolution);
        if !self.is_error(ret_ty) {
            self.record_method(
                expr,
                ResolvedMethod {
                    kind: MethodKind::Intrinsic(resolution.id),
                    receiver_adjust: ReceiverAdjust::None,
                    receiver_ty: resolution.receiver_ty,
                    receiver_form: resolution.form,
                    receiver_chain: receiver_chain.clone(),
                    receiver_derefs: if receiver_chain.is_empty() {
                        resolution.derefs
                    } else {
                        0
                    },
                    array_to_slice: resolution.array_to_slice,
                    arg_tys,
                    ret_ty,
                },
            );
        }
        ret_ty
    }

    /// Returns whether an exclusive intrinsic receiver is writable after the
    /// reference and deref steps already selected.
    fn receiver_is_writable_with_chain(
        &self,
        place: Option<&ResolvedPlace>,
        resolution: &Resolution,
        chain: &[DerefStep],
    ) -> bool {
        if resolution.form == ReceiverForm::Value {
            return true;
        }
        if chain.is_empty() && resolution.derefs > 0 {
            return true;
        }
        if chain.iter().any(|step| {
            matches!(
                step,
                DerefStep::Ref {
                    kind: RefKind::Exclusive
                }
            )
        }) {
            return true;
        }
        match place {
            Some(place) => {
                self.root_is_writable(place.root) || place.deref == Some(RefKind::Exclusive)
            }
            None => true,
        }
    }

    /// Looks up a user method on a nominal receiver before intrinsic lookup.
    ///
    /// An inherent candidate wins; otherwise matching trait impls are searched.
    /// A type parameter searches only its visible bounds. The receiver is not a
    /// nominal type in [`UserLookup::NotAStruct`], so the caller falls through to
    /// the intrinsic catalog.
    fn user_method_target(
        &mut self,
        receiver_ty: TyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        let mut base = receiver_ty;
        while let TyKind::Ref { pointee, .. } = self.hir.ty_ctxt().kind(base) {
            base = pointee;
        }
        match self.hir.ty_ctxt().kind(base) {
            TyKind::Adt { .. } => {
                self.adimpl_method_target(base, receiver_ty, name, name_span, qualified)
            }
            TyKind::Param(param) => {
                self.bound_method_target(base, param, name, name_span, qualified)
            }
            TyKind::Projection { .. } => {
                self.projection_method_target(base, name, name_span, qualified)
            }
            TyKind::Str => self.str_method_target(base, receiver_ty, name, name_span, qualified),
            TyKind::Error => UserLookup::Rejected,
            _ => self.primitive_method_target(base, receiver_ty, name, name_span, qualified),
        }
    }

    /// Looks up an inherent `impl str` method before trait or catalog lookup.
    ///
    /// A registered method wins over a trait method and over a catalog entry
    /// with the same name, matching nominal inherent lookup. When the name is
    /// not registered, the trait and catalog paths remain available.
    fn str_method_target(
        &mut self,
        base: TyId,
        receiver_ty: TyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        if qualified.is_some() {
            return self.primitive_method_target(base, receiver_ty, name, name_span, qualified);
        }
        let count = self.hir.str_methods(name).len();
        if count == 0 {
            return self.primitive_method_target(base, receiver_ty, name, name_span, qualified);
        }
        if count > 1 {
            self.error(
                codes::E3045,
                name_span,
                format!(
                    "more than one inherent impl declares `{}` for `{}`",
                    self.interner.resolve(name),
                    self.ty_text(base)
                ),
            )
            .help("remove one of the overlapping inherent methods")
            .emit();
            return UserLookup::Rejected;
        }
        let function = self.hir.str_methods(name)[0];
        let Some(receiver) = self.hir.receiver(function) else {
            self.report_associated_as_method(base, name, name_span);
            return UserLookup::Rejected;
        };
        UserLookup::Method(UserMethod::Concrete {
            function,
            receiver,
            source: MethodSource::Inherent,
            self_ty: base,
            seed: FxHashMap::default(),
            const_seed: FxHashMap::default(),
        })
    }

    /// Looks up a trait method implemented for a primitive, tuple, or reference.
    ///
    /// Implemented traits take precedence over the intrinsic catalog, so a
    /// user trait can give a primitive a method with an intrinsic name. When no
    /// impl declares the name, the caller falls through to the catalog.
    fn primitive_method_target(
        &mut self,
        base: TyId,
        receiver_ty: TyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        if qualified.is_none()
            && let Some(found) = self.inherent_method_target(base, name, name_span)
        {
            return found;
        }
        let candidates = self.trait_impl_candidates(receiver_ty, base, name, qualified);
        match candidates.len() {
            0 => UserLookup::NotAStruct,
            1 => {
                let candidate = candidates.into_iter().next().unwrap();
                UserLookup::Method(candidate.into_user_method())
            }
            _ => {
                let traits: Vec<DefId> = candidates
                    .iter()
                    .map(|candidate| candidate.trait_def)
                    .collect();
                self.report_ambiguous_trait_method(base, name, name_span, &traits);
                UserLookup::Rejected
            }
        }
    }

    /// Returns every trait impl whose self type matches the receiver.
    ///
    /// The unpeeled receiver is tried first, so an impl for a reference type is
    /// reachable; the peeled base is the automatic-deref fallback.
    fn trait_impl_candidates(
        &self,
        receiver_ty: TyId,
        base: TyId,
        name: Symbol,
        qualified: Option<seal_ty::TraitRef>,
    ) -> Vec<TraitCandidate> {
        let mut candidates = Vec::new();
        for implementation in self.hir.ty_ctxt().trait_impls_matching(receiver_ty) {
            if let Some(candidate) =
                self.match_trait_candidate(implementation, receiver_ty, name, qualified)
            {
                candidates.push(candidate);
            }
        }
        if !candidates.is_empty() || receiver_ty == base {
            return candidates;
        }
        let mut seen: FxHashSet<DefId> = FxHashSet::default();
        for implementation in self.hir.ty_ctxt().trait_impls_matching(base) {
            if !seen.insert(implementation.def) {
                continue;
            }
            if let Some(candidate) =
                self.match_trait_candidate(implementation, base, name, qualified)
            {
                candidates.push(candidate);
            }
        }
        candidates
    }

    /// Matches one trait impl against `self_ty` and checks that it provides
    /// `name` for the requested trait, if any.
    fn match_trait_candidate(
        &self,
        implementation: seal_ty::TraitImplDef,
        self_ty: TyId,
        name: Symbol,
        qualified: Option<seal_ty::TraitRef>,
    ) -> Option<TraitCandidate> {
        if let Some(qualified) = qualified
            && implementation.trait_ref.trait_def != qualified.trait_def
        {
            return None;
        }
        let pattern = implementation.trait_ref.self_ty;
        let mut seed = FxHashMap::default();
        let mut const_seed = FxHashMap::default();
        let tcx = self.hir.ty_ctxt();
        if !seal_ty::match_template_with_consts(tcx, pattern, self_ty, &mut seed, &mut const_seed) {
            return None;
        }
        if let Some(qualified) = qualified {
            let patterns = tcx.substs_args(implementation.trait_ref.args);
            let expected = tcx.substs_args(qualified.args);
            if patterns.len() != expected.len() {
                return None;
            }
            for (pattern, expected) in patterns.into_iter().zip(expected) {
                let matches = match (pattern, expected) {
                    (seal_ty::GenericArg::Type(pattern), seal_ty::GenericArg::Type(expected)) => {
                        seal_ty::match_template_with_consts(
                            tcx,
                            pattern,
                            expected,
                            &mut seed,
                            &mut const_seed,
                        )
                    }
                    (seal_ty::GenericArg::Const(pattern), seal_ty::GenericArg::Const(expected)) => {
                        seal_ty::match_const_arg(pattern, expected, &mut const_seed)
                    }
                    (seal_ty::GenericArg::Type(_), seal_ty::GenericArg::Const(_))
                    | (seal_ty::GenericArg::Const(_), seal_ty::GenericArg::Type(_)) => false,
                };
                if !matches {
                    return None;
                }
            }
        }
        let kind = if let Some(function) = implementation.method(name) {
            let receiver = self.hir.receiver(function)?;
            TraitCandidateKind::Provided { function, receiver }
        } else {
            let method = self
                .hir
                .trait_definition(implementation.trait_ref.trait_def)
                .and_then(|definition| definition.method(name).cloned())
                .filter(|method| self.hir.body_of(method.def).is_some())?;
            method.receiver?;
            TraitCandidateKind::Default {
                trait_ref: self.instantiate_trait_ref(&implementation, self_ty, &seed, &const_seed),
                method,
            }
        };
        if let Some(qualified) = qualified
            && self_ty != qualified.self_ty
        {
            return None;
        }
        Some(TraitCandidate {
            trait_def: implementation.trait_ref.trait_def,
            kind,
            seed,
            const_seed,
            self_ty,
        })
    }

    /// Builds the concrete trait reference for an impl selected by its self
    /// type. A default method has no impl function, so its `[Self, args]`
    /// substitution must come from the matched impl header itself.
    fn instantiate_trait_ref(
        &self,
        implementation: &seal_ty::TraitImplDef,
        self_ty: TyId,
        seed: &FxHashMap<seal_ty::ParamTyId, TyId>,
        const_seed: &FxHashMap<ConstParamId, ConstArg>,
    ) -> seal_ty::TraitRef {
        let tcx = self.hir.ty_ctxt();
        let impl_arguments: Vec<seal_ty::GenericArg> = implementation
            .generics
            .params
            .iter()
            .map(|parameter| match parameter.kind {
                seal_ty::GenericParamKind::Type(param) => seal_ty::GenericArg::Type(
                    seed.get(&param)
                        .copied()
                        .unwrap_or_else(|| tcx.param_ty(param)),
                ),
                seal_ty::GenericParamKind::Const { param, .. } => seal_ty::GenericArg::Const(
                    const_seed
                        .get(&param)
                        .copied()
                        .unwrap_or(ConstArg::Param(param)),
                ),
            })
            .collect();
        let substs = tcx.generic_substs(&impl_arguments);
        let trait_arguments: Vec<seal_ty::GenericArg> = tcx
            .substs_args(implementation.trait_ref.args)
            .into_iter()
            .map(|argument| tcx.substitute_generic_arg(argument, substs))
            .collect();
        seal_ty::TraitRef::new(
            implementation.trait_ref.trait_def,
            self_ty,
            tcx.generic_substs(&trait_arguments),
        )
    }

    /// Looks up an inherent impl method whose target matches `base`.
    ///
    /// Inherent methods are the first answer for every receiver: an impl the
    /// standard library registered for a primitive is the method the source
    /// asked for, exactly as a nominal inherent method wins over a trait method.
    /// `None` means no impl declares the name for this receiver, so the caller
    /// falls through to the trait and catalog paths.
    fn inherent_method_target(
        &mut self,
        base: TyId,
        name: Symbol,
        name_span: Span,
    ) -> Option<UserLookup> {
        let mut inherent = Vec::new();
        for implementation in self.hir.inherent_impls() {
            let Some(function) = implementation
                .methods
                .iter()
                .find_map(|(candidate, def)| (*candidate == name).then_some(*def))
            else {
                continue;
            };
            let mut seed = FxHashMap::default();
            let mut const_seed = FxHashMap::default();
            if seal_ty::match_template_with_consts(
                self.hir.ty_ctxt(),
                implementation.self_ty,
                base,
                &mut seed,
                &mut const_seed,
            ) {
                inherent.push((function, seed, const_seed));
            }
        }
        if inherent.len() > 1 {
            self.error(
                codes::E3045,
                name_span,
                format!(
                    "more than one inherent impl declares `{}` for `{}`",
                    self.interner.resolve(name),
                    self.ty_text(base)
                ),
            )
            .help("remove one of the overlapping inherent methods")
            .emit();
            return Some(UserLookup::Rejected);
        }
        let (function, seed, const_seed) = inherent.pop()?;
        Some(match self.hir.receiver(function) {
            Some(receiver) => UserLookup::Method(UserMethod::Concrete {
                function,
                receiver,
                source: MethodSource::Inherent,
                self_ty: base,
                seed,
                const_seed,
            }),
            None => {
                self.report_associated_as_method(base, name, name_span);
                UserLookup::Rejected
            }
        })
    }

    fn adimpl_method_target(
        &mut self,
        base: TyId,
        receiver_ty: TyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        if qualified.is_none()
            && let Some(found) = self.inherent_method_target(base, name, name_span)
        {
            return found;
        }

        let candidates = self.trait_impl_candidates(receiver_ty, base, name, qualified);
        match candidates.len() {
            0 => UserLookup::Missing,
            1 => {
                let candidate = candidates.into_iter().next().unwrap();
                UserLookup::Method(candidate.into_user_method())
            }
            _ => {
                let traits: Vec<DefId> = candidates
                    .iter()
                    .map(|candidate| candidate.trait_def)
                    .collect();
                self.report_ambiguous_trait_method(base, name, name_span, &traits);
                UserLookup::Rejected
            }
        }
    }

    fn bound_method_target(
        &mut self,
        base: TyId,
        param: seal_ty::ParamTyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        let traits = self.visible_traits(param);
        self.trait_bound_method_target(base, &traits, name, name_span, qualified)
    }

    /// Looks up a method provided by the bounds of an associated type.
    ///
    /// `<F as Factory>::Sink` is not a nominal type, so the only methods it has
    /// are the ones its declaration promises: `type Sink: Sink`. The bounds are
    /// lowered against the declaration's own `Self`, so they are instantiated
    /// with the projection's self type and arguments before lookup.
    fn projection_method_target(
        &mut self,
        base: TyId,
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        let traits = self.projection_traits(base);
        self.trait_bound_method_target(base, &traits, name, name_span, qualified)
    }

    /// Returns the trait bounds an associated-type projection promises.
    ///
    /// The bounds come from the declaration, already instantiated for this use
    /// site, and each one also contributes its supertraits.
    fn projection_traits(&self, projection: TyId) -> Vec<seal_ty::TraitRef> {
        let mut traits = Vec::new();
        for bound in projection::projection_bounds(self.hir, projection) {
            let seal_ty::Bound::Trait(trait_ref) = bound else {
                continue;
            };
            self.collect_visible_traits(trait_ref, &mut traits);
        }
        traits
    }

    /// Looks up a method in a set of trait bounds.
    ///
    /// A qualified call must name a bound the receiver has; an unqualified one
    /// collects every bound that declares the name. More than one candidate is
    /// ambiguous, because the call does not say which trait it means.
    fn trait_bound_method_target(
        &mut self,
        base: TyId,
        traits: &[seal_ty::TraitRef],
        name: Symbol,
        name_span: Span,
        qualified: Option<seal_ty::TraitRef>,
    ) -> UserLookup {
        let mut candidates = Vec::new();
        if let Some(qualified) = qualified {
            let method = self
                .hir
                .trait_definition(qualified.trait_def)
                .and_then(|definition| definition.method(name).cloned());
            if qualified.self_ty == base
                && traits.contains(&qualified)
                && let Some(method) = method
                && method.receiver.is_some()
            {
                candidates.push(UserMethod::Bound {
                    trait_ref: qualified,
                    method,
                    self_ty: base,
                });
            }
        } else {
            for trait_ref in traits {
                let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
                    continue;
                };
                let Some(method) = definition.method(name) else {
                    continue;
                };
                if method.receiver.is_none() {
                    continue;
                }
                candidates.push(UserMethod::Bound {
                    trait_ref: *trait_ref,
                    method: method.clone(),
                    self_ty: base,
                });
            }
        }
        match candidates.len() {
            0 => UserLookup::Missing,
            1 => UserLookup::Method(candidates.pop().unwrap()),
            _ => {
                self.error(
                    codes::E3040,
                    name_span,
                    format!(
                        "the method `{}` on `{}` is provided by more than one bound",
                        self.interner.resolve(name),
                        self.ty_text(base)
                    ),
                )
                .help("remove one of the bounds, or add an inherent method")
                .emit();
                UserLookup::Rejected
            }
        }
    }

    /// Returns every trait visible on `param`, including supertraits.
    pub(super) fn visible_traits(&self, param: seal_ty::ParamTyId) -> Vec<seal_ty::TraitRef> {
        let mut traits = Vec::new();
        for bound in self.env.bounds(param) {
            let seal_ty::Bound::Trait(trait_ref) = bound else {
                continue;
            };
            self.collect_visible_traits(*trait_ref, &mut traits);
        }
        traits
    }

    fn collect_visible_traits(
        &self,
        trait_ref: seal_ty::TraitRef,
        traits: &mut Vec<seal_ty::TraitRef>,
    ) {
        if traits.contains(&trait_ref) {
            return;
        }
        traits.push(trait_ref);
        let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
            return;
        };
        for supertrait in &definition.supertraits {
            let Some(instantiated) = self
                .hir
                .ty_ctxt()
                .instantiate_supertrait(*supertrait, trait_ref)
            else {
                continue;
            };
            self.collect_visible_traits(instantiated, traits);
        }
    }

    pub(super) fn report_associated_as_method(&self, base: TyId, name: Symbol, span: Span) {
        self.error(
            codes::E2019,
            span,
            format!(
                "`{}` is an associated function, not a method",
                self.interner.resolve(name)
            ),
        )
        .help(format!(
            "call it as `{}::{}()`, or give it a `self` receiver",
            self.ty_text(base),
            self.interner.resolve(name)
        ))
        .emit();
    }

    pub(super) fn report_ambiguous_trait_method(
        &self,
        base: TyId,
        name: Symbol,
        span: Span,
        traits: &[DefId],
    ) {
        let traits = traits
            .iter()
            .map(|definition| {
                format!(
                    "`{}`",
                    self.interner
                        .resolve(self.hir.definitions().name(*definition))
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.error(
            codes::E2028,
            span,
            format!(
                "the method `{}` on `{}` is declared by more than one trait",
                self.interner.resolve(name),
                self.ty_text(base)
            ),
        )
        .help(format!(
            "the traits are {traits}; rename the method in one of them, or add an inherent method"
        ))
        .emit();
    }

    fn check_user_method(&mut self, call: UserCall<'_>, flow: &mut Flow) -> TyId {
        let UserCall {
            expr,
            receiver,
            receiver_ty,
            receiver_place,
            receiver_chain,
            target,
            name,
            name_span,
            generic_args,
            args,
            qualified,
            span,
            expected,
        } = call;
        let drop_call = match &target {
            UserMethod::Concrete { source, .. } => {
                matches!(source, MethodSource::Trait(trait_def) if self.hir.is_drop_trait(*trait_def))
            }
            UserMethod::Bound { method, .. } => method.def == self.hir.drop_method(),
        };
        if drop_call {
            self.report_drop_call(span);
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            return self.error_ty();
        }
        match &target {
            UserMethod::Concrete {
                function,
                source: MethodSource::Inherent,
                ..
            } => self.warn_deprecated(*function, name_span),
            UserMethod::Concrete {
                function,
                source: MethodSource::Trait(trait_def),
                ..
            } => {
                self.warn_deprecated(*function, name_span);
                if let Some(method) = self
                    .hir
                    .trait_definition(*trait_def)
                    .and_then(|definition| definition.method(name).map(|method| method.def))
                {
                    self.warn_deprecated(method, name_span);
                }
            }
            UserMethod::Bound { method, .. } => self.warn_deprecated(method.def, name_span),
        }
        // The reachable declaration is the method itself for an inherent
        // impl, and the trait for a trait method: a trait method inherits the
        // trait's visibility and cannot widen it.
        let visibility_def = match &target {
            UserMethod::Concrete {
                function,
                source: MethodSource::Inherent,
                ..
            } => Some(*function),
            UserMethod::Concrete {
                source: MethodSource::Trait(trait_def),
                ..
            } => Some(*trait_def),
            UserMethod::Bound { trait_ref, .. } => Some(trait_ref.trait_def),
        };
        if let Some(def) = visibility_def {
            let _ = self.require_item_visible(def, span);
        }
        if let UserMethod::Concrete { function, .. } = &target {
            if self.hir.is_macro_helper(*function) {
                self.check_macro_helper_call(*function, span);
            }
        }
        let is_unsafe = match &target {
            UserMethod::Concrete { function, .. } => self
                .signature(*function)
                .is_some_and(|signature| signature.is_unsafe),
            UserMethod::Bound { method, .. } => method.is_unsafe,
        };
        self.require_unsafe_call(span, is_unsafe, name);
        match target {
            UserMethod::Concrete {
                function,
                receiver: receiver_kind,
                source,
                self_ty,
                seed,
                const_seed,
            } => self.check_concrete_method(
                ConcreteCall {
                    expr,
                    receiver,
                    receiver_ty,
                    receiver_place,
                    receiver_chain: receiver_chain.clone(),
                    function,
                    receiver_kind,
                    source,
                    self_ty,
                    seed,
                    const_seed,
                    name,
                    generic_args,
                    args,
                    require_exact_receiver: qualified,
                    span,
                    expected,
                },
                flow,
            ),
            UserMethod::Bound {
                trait_ref,
                method,
                self_ty,
            } => self.check_bound_method(
                BoundCall {
                    expr,
                    receiver,
                    receiver_ty,
                    receiver_place,
                    receiver_chain,
                    trait_ref,
                    method,
                    self_ty,
                    name,
                    generic_args,
                    args,
                    require_exact_receiver: qualified,
                    span,
                    expected,
                },
                flow,
            ),
        }
    }

    fn check_concrete_method(&mut self, call: ConcreteCall<'_>, flow: &mut Flow) -> TyId {
        let ConcreteCall {
            expr,
            receiver,
            receiver_ty,
            receiver_place,
            receiver_chain,
            function,
            receiver_kind,
            source,
            self_ty,
            seed,
            const_seed,
            name,
            generic_args,
            args,
            require_exact_receiver,
            span,
            expected,
        } = call;
        let generics = self
            .hir
            .generics(function)
            .map(|generics| generics.params)
            .unwrap_or_default();
        let explicit = self.method_type_arguments(generic_args.as_ref(), &generics, span);
        let instantiated = self.instantiate_function_with_consts(
            function,
            &seed,
            &const_seed,
            explicit.as_deref(),
            expected,
        );
        let Some(expected_receiver) = instantiated.params.first().copied() else {
            self.report_missing_method(receiver_ty, name, self.body().expr(receiver).span);
            return self.error_ty();
        };
        let adjust = self.receiver_adjustment(
            receiver,
            receiver_ty,
            self_ty,
            expected_receiver,
            receiver_kind,
            name,
        );
        if require_exact_receiver && !matches!(adjust, ReceiverAdjust::None) {
            self.mismatch(
                self.body().expr(receiver).span,
                expected_receiver,
                receiver_ty,
            );
            return self.error_ty();
        }
        self.check_receiver(ReceiverCheck {
            receiver,
            base_ty: self_ty,
            place: receiver_place.as_ref(),
            chain: &receiver_chain,
            adjust,
            kind: receiver_kind,
            name,
            span,
        });
        let expected_args = instantiated.params.len().saturating_sub(1);
        if expected_args != args.len() {
            self.error(
                codes::E3028,
                span,
                format!(
                    "method `{}` takes {} argument(s) but {} were supplied",
                    self.interner.resolve(name),
                    expected_args,
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter after the receiver")
            .emit();
        }
        for (index, arg) in args.iter().enumerate() {
            match instantiated.params.get(index + 1) {
                Some(expected) => self.check_expr(*arg, *expected, flow),
                None => {
                    self.infer_expr(*arg, None, flow);
                }
            }
        }
        let Some((params, ret_ty, _)) =
            self.finish_function_instantiation(expr, function, instantiated, span)
        else {
            return self.error_ty();
        };
        if !self.is_error(ret_ty) {
            let kind = match source {
                MethodSource::Inherent => MethodKind::User {
                    function,
                    receiver: receiver_kind,
                },
                MethodSource::Trait(trait_def) => MethodKind::Trait {
                    function,
                    receiver: receiver_kind,
                    trait_def,
                },
            };
            self.record_method(
                expr,
                ResolvedMethod {
                    kind,
                    receiver_adjust: adjust,
                    receiver_ty: self_ty,
                    receiver_form: ReceiverForm::Place,
                    receiver_chain,
                    receiver_derefs: 0,
                    array_to_slice: false,
                    arg_tys: params.into_iter().skip(1).collect(),
                    ret_ty,
                },
            );
        }
        ret_ty
    }

    fn check_bound_method(&mut self, call: BoundCall<'_>, flow: &mut Flow) -> TyId {
        let BoundCall {
            expr,
            receiver,
            receiver_ty,
            receiver_place,
            receiver_chain,
            trait_ref,
            method,
            self_ty,
            name,
            generic_args,
            args,
            require_exact_receiver,
            span,
            expected,
        } = call;
        let receiver_kind =
            trait_receiver_kind(method.receiver.expect("bound methods require a receiver"));
        let explicit =
            self.method_type_arguments(generic_args.as_ref(), &method.generics.params, span);
        let Some(instantiated) =
            self.instantiate_trait_method(trait_ref, &method, explicit.as_deref(), expected)
        else {
            return self.error_ty();
        };
        let expected_receiver = match receiver_kind {
            ReceiverKind::Value => self_ty,
            ReceiverKind::Shared => self.ref_ty(RefKind::Shared, self_ty),
            ReceiverKind::Exclusive => self.ref_ty(RefKind::Exclusive, self_ty),
        };
        let adjust = self.receiver_adjustment(
            receiver,
            receiver_ty,
            self_ty,
            expected_receiver,
            receiver_kind,
            name,
        );
        if require_exact_receiver && !matches!(adjust, ReceiverAdjust::None) {
            self.mismatch(
                self.body().expr(receiver).span,
                expected_receiver,
                receiver_ty,
            );
            return self.error_ty();
        }
        self.check_receiver(ReceiverCheck {
            receiver,
            base_ty: self_ty,
            place: receiver_place.as_ref(),
            chain: &receiver_chain,
            adjust,
            kind: receiver_kind,
            name,
            span,
        });
        let Some((params, ret_ty, _)) =
            self.finish_trait_method_call(expr, instantiated, &method, args, flow, span)
        else {
            return self.error_ty();
        };
        if !self.is_error(ret_ty) {
            self.record_method(
                expr,
                ResolvedMethod {
                    kind: MethodKind::TraitBound {
                        trait_def: trait_ref.trait_def,
                        method: method.def,
                        receiver: receiver_kind,
                    },
                    receiver_adjust: adjust,
                    receiver_ty: self_ty,
                    receiver_form: ReceiverForm::Place,
                    receiver_chain,
                    receiver_derefs: 0,
                    array_to_slice: false,
                    arg_tys: params,
                    ret_ty,
                },
            );
        }
        ret_ty
    }

    pub(super) fn method_type_arguments(
        &mut self,
        generic_args: Option<&MethodGenericArgs>,
        generics: &[seal_ty::GenericParamDef],
        span: Span,
    ) -> Option<Vec<seal_ty::GenericArg>> {
        let generic_args = generic_args?;
        let expected = generics.len();
        let const_count = generics
            .iter()
            .filter(|parameter| parameter.is_const())
            .count();
        if generic_args.args.len() != expected {
            let noun = if const_count == 0 {
                "type "
            } else {
                "generic "
            };
            let help = if const_count == 0 {
                "supply exactly one type argument per method parameter, or omit the list"
            } else {
                "supply exactly one type or const argument per method parameter, or omit the list"
            };
            self.error(
                codes::E3044,
                span,
                format!(
                    "this method takes {expected} {noun}argument(s), but {} were supplied",
                    generic_args.args.len()
                ),
            )
            .help(help)
            .emit();
            return None;
        }
        let mut arguments = Vec::with_capacity(expected);
        for (parameter, argument) in generics.iter().zip(&generic_args.args) {
            arguments.push(self.resolve_method_argument(parameter, argument));
        }
        Some(arguments)
    }

    fn resolve_method_argument(
        &mut self,
        parameter: &seal_ty::GenericParamDef,
        argument: &MethodGenericArg,
    ) -> seal_ty::GenericArg {
        let span = match argument {
            MethodGenericArg::Type { span, .. }
            | MethodGenericArg::ConstPath { span, .. }
            | MethodGenericArg::ConstExpr { span, .. } => *span,
        };
        match (&parameter.kind, argument) {
            (seal_ty::GenericParamKind::Type(_), MethodGenericArg::Type { ty, .. }) => {
                seal_ty::GenericArg::Type(*ty)
            }
            (
                seal_ty::GenericParamKind::Const { ty, .. },
                MethodGenericArg::ConstPath {
                    param: Some(param), ..
                },
            ) => {
                let data = self.hir.ty_ctxt().const_param_data(*param);
                if !self.hir.ty_ctxt().same_type(data.ty, *ty) {
                    let found = self.ty_text(data.ty);
                    let wanted = self.ty_text(*ty);
                    self.error(
                        codes::E3155,
                        span,
                        format!(
                            "the const parameter `{}` has type `{found}`, expected `{wanted}`",
                            self.interner.resolve(data.name)
                        ),
                    )
                    .emit();
                    return seal_ty::GenericArg::Const(ConstArg::Error);
                }
                seal_ty::GenericArg::Const(ConstArg::Param(*param))
            }
            (
                seal_ty::GenericParamKind::Const { ty, .. },
                MethodGenericArg::ConstPath { param: None, .. },
            ) => seal_ty::GenericArg::Const(ConstArg::Hole { ty: *ty }),
            (
                seal_ty::GenericParamKind::Const { ty, .. },
                MethodGenericArg::ConstExpr { def, args, .. },
            ) => {
                self.hir.ty_ctxt().resolve_deferred_const_body(*def, *ty);
                seal_ty::GenericArg::Const(ConstArg::Unevaluated {
                    def: *def,
                    args: *args,
                })
            }
            (seal_ty::GenericParamKind::Type(_), MethodGenericArg::ConstPath { .. })
            | (seal_ty::GenericParamKind::Type(_), MethodGenericArg::ConstExpr { .. }) => {
                self.error(
                    codes::E3157,
                    span,
                    "a const argument was supplied where a type argument is required",
                )
                .help("write a type argument instead")
                .emit();
                seal_ty::GenericArg::Type(self.error_ty())
            }
            (seal_ty::GenericParamKind::Const { .. }, MethodGenericArg::Type { .. }) => {
                self.error(
                    codes::E3157,
                    span,
                    "a type was supplied where a const argument is required",
                )
                .help("write a const parameter name or a scalar literal")
                .emit();
                seal_ty::GenericArg::Const(ConstArg::Error)
            }
        }
    }

    fn receiver_adjustment(
        &mut self,
        receiver: HirExprId,
        receiver_ty: TyId,
        base_ty: TyId,
        expected: TyId,
        receiver_kind: ReceiverKind,
        name: Symbol,
    ) -> ReceiverAdjust {
        let tcx = self.hir.ty_ctxt();
        if tcx.same_type(receiver_ty, expected) {
            return ReceiverAdjust::None;
        }
        if tcx.same_type(receiver_ty, base_ty) {
            return match receiver_kind {
                ReceiverKind::Value => ReceiverAdjust::None,
                ReceiverKind::Shared => ReceiverAdjust::SharedBorrow,
                ReceiverKind::Exclusive => ReceiverAdjust::ExclusiveBorrow,
            };
        }
        if receiver_kind == ReceiverKind::Shared
            && matches!(
                tcx.kind(receiver_ty),
                TyKind::Ref {
                    kind: RefKind::Exclusive,
                    pointee,
                    ..
                } if tcx.same_type(pointee, base_ty)
            )
            && tcx.same_type(expected, self.ref_ty(RefKind::Shared, base_ty))
        {
            return ReceiverAdjust::SharedReborrow;
        }
        self.error(
            codes::E3031,
            self.body().expr(receiver).span,
            format!(
                "method `{}` expects `{}`, but the receiver has type `{}`",
                self.interner.resolve(name),
                self.ty_text(expected),
                self.ty_text(receiver_ty)
            ),
        )
        .help(
            "adjust the receiver to match the method signature; a `*mut T` receiver can be reborrowed as `*T` for a read-only method",
        )
        .emit();
        ReceiverAdjust::None
    }

    fn check_receiver(&mut self, check: ReceiverCheck<'_>) {
        let ReceiverCheck {
            receiver,
            base_ty,
            place: receiver_place,
            chain: receiver_chain,
            adjust,
            kind: receiver_kind,
            name,
            span,
        } = check;
        let guard_receiver = self.guard_binding_place(receiver_place).is_some();
        if receiver_kind == ReceiverKind::Value
            && adjust == ReceiverAdjust::None
            && !self.is_copy(base_ty)
        {
            if guard_receiver {
                if let Some(place) = receiver_place {
                    self.report_guard_consume(span, place);
                }
            } else if !receiver_chain.is_empty() {
                self.report_move_out_of_autoderef(base_ty, self.body().expr(receiver).span);
            } else if receiver_place.is_some_and(|place| place.contains_deref()) {
                self.report_move_out_of_reference(base_ty, self.body().expr(receiver).span);
            }
        }
        if receiver_kind == ReceiverKind::Exclusive && guard_receiver {
            if let Some(place) = receiver_place {
                self.report_guard_violation(span, place, place.ty, GuardViolation::MutableBorrow);
            }
        } else if adjust == ReceiverAdjust::ExclusiveBorrow
            && !self.receiver_place_is_writable_with_chain(receiver_place, receiver_chain)
        {
            self.error(
                codes::E3029,
                self.body().expr(receiver).span,
                format!(
                    "method `{}` needs to modify its receiver",
                    self.interner.resolve(name)
                ),
            )
            .help("declare the binding with `let mut`, or pass an exclusive reference")
            .emit();
        }
    }

    fn receiver_place_is_writable_with_chain(
        &self,
        place: Option<&ResolvedPlace>,
        chain: &[DerefStep],
    ) -> bool {
        if chain.iter().any(|step| {
            matches!(
                step,
                DerefStep::Ref {
                    kind: RefKind::Exclusive
                }
            )
        }) {
            return true;
        }
        match place {
            Some(place) => {
                self.root_is_writable(place.root) || place.deref == Some(RefKind::Exclusive)
            }
            None => true,
        }
    }

    fn resolve_method(
        &self,
        receiver: HirExprId,
        receiver_ty: TyId,
        receiver_place: Option<&crate::results::ResolvedPlace>,
        name: Symbol,
        name_span: Span,
        original_ty: TyId,
    ) -> Option<Resolution> {
        let mut ty = receiver_ty;
        let mut derefs = 0;
        let mut refs = Vec::new();
        let mut slice_ref_kind = None;
        let (owner, base_ty, form) = loop {
            match self.hir.ty_ctxt().kind(ty) {
                TyKind::Ref { kind, pointee, .. } => {
                    if let TyKind::Slice { element: _ } = self.hir.ty_ctxt().kind(pointee) {
                        slice_ref_kind = Some(kind);
                        break (MethodOwner::Slice, pointee, ReceiverForm::Value);
                    }
                    refs.push(kind);
                    derefs += 1;
                    if derefs > MAX_AUTODEREF_STEPS {
                        self.error(
                            codes::E3027,
                            name_span,
                            "method receiver has too many reference layers",
                        )
                        .help("dereference the receiver explicitly before calling the method")
                        .emit();
                        return None;
                    }
                    ty = pointee;
                }
                TyKind::Int(_) => break (MethodOwner::Int, ty, ReceiverForm::Place),
                TyKind::Uint(_) => break (MethodOwner::Uint, ty, ReceiverForm::Place),
                TyKind::Float(_) => break (MethodOwner::Float, ty, ReceiverForm::Place),
                TyKind::Bool => break (MethodOwner::Bool, ty, ReceiverForm::Place),
                TyKind::Char => break (MethodOwner::Char, ty, ReceiverForm::Place),
                TyKind::Array { .. } => break (MethodOwner::Array, ty, ReceiverForm::Place),
                TyKind::Slice { .. } => break (MethodOwner::Slice, ty, ReceiverForm::Value),
                TyKind::Str => break (MethodOwner::Str, ty, ReceiverForm::Value),
                TyKind::RawPtr { .. } => break (MethodOwner::RawPtr, ty, ReceiverForm::Value),
                TyKind::Error => return None,
                _ => {
                    self.report_missing_method(original_ty, name, name_span);
                    return None;
                }
            }
        };
        let _ = receiver;

        let method_name = self.interner.resolve(name);
        let mut array_to_slice = false;
        let shape = self.method_shape(owner, base_ty);
        let id = match seal_methods::find_for(owner, method_name, shape) {
            Some(id) => id,
            None if owner == MethodOwner::Array => {
                let slice_shape = PrimitiveShape::new(MethodOwner::Slice, 0, false);
                match seal_methods::find_for(MethodOwner::Slice, method_name, slice_shape) {
                    Some(id) => {
                        array_to_slice = true;
                        id
                    }
                    None => {
                        self.report_missing_method(original_ty, name, name_span);
                        return None;
                    }
                }
            }
            None => {
                self.report_missing_method(original_ty, name, name_span);
                return None;
            }
        };
        let def = id.def();
        let element_ty = match self.hir.ty_ctxt().kind(base_ty) {
            TyKind::Array { element, .. } => element,
            TyKind::Slice { element } => element,
            TyKind::RawPtr { pointee, .. } => pointee,
            _ => base_ty,
        };
        // The pointee contract is checked before the `unsafe` gate: a call that
        // cannot run must report its cause, not the missing block that would
        // guard an operation the pointee does not support.
        if def.owner == MethodOwner::RawPtr {
            let TyKind::RawPtr { kind, .. } = self.hir.ty_ctxt().kind(base_ty) else {
                return None;
            };
            let byte = self.u8_ty();
            if let Some(issue) =
                raw_contract::check(def.intrinsic, kind, element_ty, self.hir.ty_ctxt(), byte)
            {
                self.report_raw_contract(def.name, issue, span_for_method(self.body(), receiver));
                return None;
            }
        }
        if def.unsafe_op && self.unsafe_depth == 0 {
            self.error(
                codes::E3070,
                span_for_method(self.body(), receiver),
                format!("calling `{}` requires an `unsafe` block", def.name),
            )
            .help("wrap the call in `unsafe { ... }`")
            .emit();
        }
        if def.intrinsic == IntrinsicOp::SliceAsStrUnchecked
            && !matches!(
                self.hir.ty_ctxt().kind(base_ty),
                TyKind::Slice { element } if element == self.u8_ty()
            )
        {
            self.error(
                codes::E3075,
                span_for_method(self.body(), receiver),
                "`as_str_unchecked` requires a byte slice",
            )
            .help("only `*[u8]` can become a `*str`")
            .emit();
        }
        if def.receiver == ReceiverMode::Exclusive && slice_ref_kind == Some(RefKind::Shared) {
            self.error(
                codes::E3029,
                self.body().expr(receiver).span,
                format!("method `{}` cannot write through a shared slice", def.name),
            )
            .help("use a `*mut [T]` receiver, or declare the slice binding as mutable")
            .emit();
        }
        if def.receiver == ReceiverMode::Exclusive && derefs > 0 && refs.contains(&RefKind::Shared)
        {
            self.error(
                codes::E3029,
                self.body().expr(receiver).span,
                format!(
                    "method `{}` cannot write through a shared reference",
                    def.name
                ),
            )
            .help("dereference a `*mut T` receiver, or declare the binding with `let mut`")
            .emit();
        }
        if def.receiver == ReceiverMode::Exclusive && derefs == 0 && form == ReceiverForm::Place {
            if let Some(place) = receiver_place {
                let writable =
                    self.root_is_writable(place.root) || place.deref == Some(RefKind::Exclusive);
                if !writable {
                    self.error(
                        codes::E3029,
                        self.body().expr(receiver).span,
                        format!(
                            "method `{}` modifies `{}`, which is not a mutable place",
                            def.name,
                            self.ty_text(base_ty)
                        ),
                    )
                    .help("declare the binding with `let mut`, or use a `*mut T` receiver")
                    .emit();
                }
            }
        }

        Some(Resolution {
            id,
            def,
            receiver_ty: base_ty,
            form,
            derefs,
            array_to_slice,
            element_ty,
        })
    }

    /// Reports a direct call to `Drop::drop`.
    ///
    /// The compiler invokes the destructor when the value's scope ends. Naming
    /// it would run it while the value is still live, releasing the same
    /// resource twice, so the call is rejected instead.
    pub(super) fn report_drop_call(&self, span: Span) {
        self.error(
            codes::E3065,
            span,
            "the destructor cannot be called directly",
        )
        .help("the compiler runs `drop` when the value goes out of scope; remove this call")
        .emit();
    }

    /// Reports a qualified call whose written trait does not provide the
    /// method for the receiver's type.
    ///
    /// The receiver is matched against the trait's implemented self type, not
    /// against an autoderef chain, so this diagnostic names the written trait
    /// and the receiver instead of suggesting a receiver adjustment that the
    /// qualified form deliberately forbids.
    fn report_missing_qualified_method(
        &self,
        receiver_ty: TyId,
        qualified: Option<seal_ty::TraitRef>,
        name: Symbol,
        span: Span,
    ) {
        let Some(qualified) = qualified else {
            self.report_missing_method(receiver_ty, name, span);
            return;
        };
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(qualified.trait_def));
        let name = self.interner.resolve(name);
        self.error(
            codes::E3027,
            span,
            format!(
                "the trait `{trait_name}` has no method `{name}` available for `{}`",
                self.ty_text(receiver_ty)
            ),
        )
        .help("check the trait implementation and the receiver's exact type")
        .emit();
    }

    pub(super) fn report_missing_method(&self, receiver_ty: TyId, name: Symbol, span: Span) {
        let name = self.interner.resolve(name);
        self.error(
            codes::E3027,
            span,
            format!(
                "no method named `{name}` is available for `{}`",
                self.ty_text(receiver_ty)
            ),
        )
        .help("check the method name, or dereference the receiver to the type that defines it")
        .emit();
    }

    fn param_ty(&self, kind: ParamKind, resolution: &Resolution) -> TyId {
        match kind {
            ParamKind::SelfValue => resolution.element_ty,
            ParamKind::Element => resolution.element_ty,
            ParamKind::Usize => self.usize_ty(),
            ParamKind::I32 => self.i32_ty(),
            ParamKind::U32 => self.u32_ty(),
            ParamKind::Isize => self.isize_ty(),
            ParamKind::Pointer => {
                let tcx = self.hir.ty_ctxt();
                match tcx.kind(resolution.receiver_ty) {
                    TyKind::RawPtr { kind, pointee } => {
                        // `copy` reads its source, so it accepts a read-only
                        // pointer to the same pointee. `offset_from` compares
                        // pointers of one type and keeps the receiver's kind.
                        let kind = if matches!(
                            resolution.def.intrinsic,
                            IntrinsicOp::PtrCopy | IntrinsicOp::PtrCopyNonOverlapping
                        ) {
                            seal_ty::RawPtrKind::Const
                        } else {
                            kind
                        };
                        tcx.raw_ptr_ty_with(kind, pointee)
                    }
                    _ => resolution.receiver_ty,
                }
            }
            ParamKind::FloatBits => self.float_bits_ty(resolution.element_ty),
            ParamKind::Bool => self.bool_ty(),
            ParamKind::SignedSame => self.signed_same_ty(resolution.receiver_ty),
            ParamKind::UnsignedSame => self.unsigned_same_ty(resolution.receiver_ty),
            ParamKind::ByteArray => self.byte_array_ty(resolution.receiver_ty),
        }
    }

    /// Returns the signed integer with the receiver's width.
    fn signed_same_ty(&self, ty: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let int = match tcx.kind(ty) {
            TyKind::Int(_) => return ty,
            TyKind::Uint(UintTy::U8) => IntTy::I8,
            TyKind::Uint(UintTy::U16) => IntTy::I16,
            TyKind::Uint(UintTy::U32) => IntTy::I32,
            TyKind::Uint(UintTy::U64) => IntTy::I64,
            TyKind::Uint(UintTy::U128) => IntTy::I128,
            TyKind::Uint(UintTy::Usize) => IntTy::Isize,
            _ => return self.error_ty(),
        };
        tcx.int_ty(int)
    }

    /// Returns the unsigned integer with the receiver's width.
    fn unsigned_same_ty(&self, ty: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let uint = match tcx.kind(ty) {
            TyKind::Uint(_) => return ty,
            TyKind::Int(IntTy::I8) => UintTy::U8,
            TyKind::Int(IntTy::I16) => UintTy::U16,
            TyKind::Int(IntTy::I32) => UintTy::U32,
            TyKind::Int(IntTy::I64) => UintTy::U64,
            TyKind::Int(IntTy::I128) => UintTy::U128,
            TyKind::Int(IntTy::Isize) => UintTy::Usize,
            _ => return self.error_ty(),
        };
        tcx.uint_ty(uint)
    }

    /// Returns the fixed byte array matching the receiver's width.
    fn byte_array_ty(&self, ty: TyId) -> TyId {
        let Some(bits) = self.integer_bits(ty) else {
            return self.error_ty();
        };
        self.array_ty(self.u8_ty(), u64::from(bits / 8))
    }

    /// Returns the unsigned integer with twice the receiver's fixed width.
    fn widened_same_ty(&self, ty: TyId) -> TyId {
        let Some(bits) = self.integer_bits(ty) else {
            return self.error_ty();
        };
        let uint = match bits {
            8 => UintTy::U16,
            16 => UintTy::U32,
            32 => UintTy::U64,
            64 => UintTy::U128,
            _ => return self.error_ty(),
        };
        self.hir.ty_ctxt().uint_ty(uint)
    }

    /// Returns the unsigned integer with the same width as a float receiver.
    fn float_bits_ty(&self, ty: TyId) -> TyId {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Float(FloatTy::F32) => self.u32_ty(),
            TyKind::Float(FloatTy::F64) => self.hir.ty_ctxt().uint_ty(UintTy::U64),
            _ => self.error_ty(),
        }
    }

    fn return_ty(&self, resolution: &Resolution) -> TyId {
        self.return_kind_ty(resolution.def.ret, resolution)
    }

    fn return_kind_ty(&self, kind: ReturnKind, resolution: &Resolution) -> TyId {
        match kind {
            ReturnKind::Same => resolution.element_ty,
            ReturnKind::Bool => self.bool_ty(),
            ReturnKind::Usize => self.usize_ty(),
            ReturnKind::I32 => self.i32_ty(),
            ReturnKind::U32 => self.u32_ty(),
            ReturnKind::Isize => self.isize_ty(),
            ReturnKind::Unit => self.unit(),
            ReturnKind::Pointer if resolution.def.intrinsic == IntrinsicOp::PtrData => {
                self.data_pointer_ty(resolution.receiver_ty)
            }
            ReturnKind::Pointer => resolution.receiver_ty,
            ReturnKind::SlicePointer => self.slice_pointer_ty(resolution.receiver_ty),
            ReturnKind::StrPointer => self.str_pointer_ty(resolution.receiver_ty),
            ReturnKind::StrReference => self.str_ref_ty(),
            ReturnKind::SliceReference => {
                let slice = self.slice_ty(self.u8_ty());
                self.ref_ty(RefKind::Shared, slice)
            }
            ReturnKind::Char => self.char_ty(),
            ReturnKind::FloatBits => self.float_bits_ty(resolution.element_ty),
            ReturnKind::SignedSame => self.signed_same_ty(resolution.receiver_ty),
            ReturnKind::UnsignedSame => self.unsigned_same_ty(resolution.receiver_ty),
            ReturnKind::ByteArray => self.byte_array_ty(resolution.receiver_ty),
            ReturnKind::WidenedSame => self.widened_same_ty(resolution.receiver_ty),
            ReturnKind::Tuple(elements) => {
                let mut types = Vec::with_capacity(elements.len());
                for element in elements {
                    let ty = self.return_kind_ty(*element, resolution);
                    if self.is_error(ty) {
                        return self.error_ty();
                    }
                    types.push(ty);
                }
                self.hir.ty_ctxt().tuple_ty(&types)
            }
        }
    }

    /// Returns `*raw [T]` with the receiver's pointer kind.
    fn slice_pointer_ty(&self, receiver_ty: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let TyKind::RawPtr { kind, pointee } = tcx.kind(receiver_ty) else {
            return self.error_ty();
        };
        if !self.is_sized(pointee) {
            return self.error_ty();
        }
        let slice = tcx.slice_ty(pointee);
        tcx.raw_ptr_ty_with(kind, slice)
    }

    /// Returns `*raw str` with the receiver's pointer kind.
    fn str_pointer_ty(&self, receiver_ty: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let TyKind::RawPtr { kind, pointee } = tcx.kind(receiver_ty) else {
            return self.error_ty();
        };
        if !matches!(
            tcx.kind(pointee),
            TyKind::Slice { element } if element == self.u8_ty()
        ) {
            return self.error_ty();
        }
        tcx.raw_ptr_ty_with(kind, tcx.str_ty())
    }

    /// Returns the thin pointer type produced by `data()`.
    ///
    /// A slice keeps its element type, a string yields `u8`, and a trait object
    /// or custom DST yields `()`: the erased representation has no useful
    /// pointee type, and the address is only an opaque handle for byte-level
    /// work.
    fn data_pointer_ty(&self, receiver_ty: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let TyKind::RawPtr { kind, pointee } = tcx.kind(receiver_ty) else {
            return receiver_ty;
        };
        let thin = match tcx.kind(pointee) {
            TyKind::Slice { element } => element,
            TyKind::Str => self.u8_ty(),
            TyKind::Dyn { .. } => self.unit(),
            _ if tcx.is_custom_dst(pointee) => self.unit(),
            _ => pointee,
        };
        tcx.raw_ptr_ty_with(kind, thin)
    }
}

/// Returns the receiver's source span.
fn span_for_method(body: &seal_hir::Body, receiver: HirExprId) -> Span {
    body.expr(receiver).span
}

/// One trait impl that could provide the called method.
struct TraitCandidate {
    trait_def: DefId,
    kind: TraitCandidateKind,
    seed: FxHashMap<seal_ty::ParamTyId, TyId>,
    const_seed: FxHashMap<ConstParamId, ConstArg>,
    /// The self type matched against the receiver, used for receiver checks.
    self_ty: TyId,
}

impl TraitCandidate {
    /// Turns the selected candidate into the concrete or symbolic call shape.
    fn into_user_method(self) -> UserMethod {
        match self.kind {
            TraitCandidateKind::Provided { function, receiver } => UserMethod::Concrete {
                function,
                receiver,
                source: MethodSource::Trait(self.trait_def),
                self_ty: self.self_ty,
                seed: self.seed,
                const_seed: self.const_seed,
            },
            TraitCandidateKind::Default { trait_ref, method } => UserMethod::Bound {
                trait_ref,
                method,
                self_ty: self.self_ty,
            },
        }
    }
}

/// How one matching trait impl provides the called method.
enum TraitCandidateKind {
    /// The impl declares a concrete function.
    Provided {
        function: DefId,
        receiver: ReceiverKind,
    },
    /// The impl omits the method and the trait supplies a default body.
    Default {
        trait_ref: seal_ty::TraitRef,
        method: seal_ty::TraitMethodDef,
    },
}

/// The user-defined resolution chosen for a method call.
enum UserMethod {
    /// A method reached through an impl block.
    Concrete {
        function: DefId,
        receiver: ReceiverKind,
        source: MethodSource,
        self_ty: TyId,
        seed: FxHashMap<seal_ty::ParamTyId, TyId>,
        const_seed: FxHashMap<ConstParamId, ConstArg>,
    },
    /// A method reached through a bound on a type parameter.
    Bound {
        trait_ref: seal_ty::TraitRef,
        method: seal_ty::TraitMethodDef,
        self_ty: TyId,
    },
}

/// Where a user method was declared.
#[derive(Clone, Copy)]
enum MethodSource {
    /// An inherent `impl Type` block.
    Inherent,
    /// An `impl Trait for Type` block, with the trait definition.
    Trait(DefId),
}

/// The result of looking for a user method before the intrinsic catalog.
enum UserLookup {
    /// The receiver is not a struct, so intrinsic lookup applies.
    NotAStruct,
    /// The receiver has no user method with this name.
    Missing,
    /// The call resolved to a user method.
    Method(UserMethod),
    /// A diagnostic was already reported and lookup must stop.
    Rejected,
}

/// The checked pieces of a user method call.
/// The result of a lookup that may have inserted autoderef steps.
enum MethodSelection {
    User {
        target: UserMethod,
        chain: Vec<DerefStep>,
        receiver_ty: TyId,
    },
    Intrinsic {
        resolution: Resolution,
        chain: Vec<DerefStep>,
    },
    Dynamic {
        object: TyId,
        chain: Vec<DerefStep>,
    },
}

/// The receiver facts needed by the shared receiver validation pass.
struct ReceiverCheck<'a> {
    receiver: HirExprId,
    base_ty: TyId,
    place: Option<&'a ResolvedPlace>,
    chain: &'a [DerefStep],
    adjust: ReceiverAdjust,
    kind: ReceiverKind,
    name: Symbol,
    span: Span,
}

/// The checked pieces of a user method call.
struct UserCall<'a> {
    expr: HirExprId,
    receiver: HirExprId,
    receiver_ty: TyId,
    receiver_place: Option<ResolvedPlace>,
    receiver_chain: Vec<DerefStep>,
    target: UserMethod,
    name: Symbol,
    name_span: Span,
    generic_args: Option<MethodGenericArgs>,
    args: &'a [HirExprId],
    qualified: bool,
    span: Span,
    expected: Option<TyId>,
}

/// One concrete impl method call.
struct ConcreteCall<'a> {
    expr: HirExprId,
    receiver: HirExprId,
    receiver_ty: TyId,
    receiver_place: Option<ResolvedPlace>,
    receiver_chain: Vec<DerefStep>,
    function: DefId,
    receiver_kind: ReceiverKind,
    source: MethodSource,
    self_ty: TyId,
    seed: FxHashMap<seal_ty::ParamTyId, TyId>,
    const_seed: FxHashMap<ConstParamId, ConstArg>,
    name: Symbol,
    generic_args: Option<MethodGenericArgs>,
    args: &'a [HirExprId],
    require_exact_receiver: bool,
    span: Span,
    expected: Option<TyId>,
}

/// One trait-bound method call.
struct BoundCall<'a> {
    expr: HirExprId,
    receiver: HirExprId,
    receiver_ty: TyId,
    receiver_place: Option<ResolvedPlace>,
    receiver_chain: Vec<DerefStep>,
    trait_ref: seal_ty::TraitRef,
    method: seal_ty::TraitMethodDef,
    self_ty: TyId,
    name: Symbol,
    generic_args: Option<MethodGenericArgs>,
    args: &'a [HirExprId],
    require_exact_receiver: bool,
    span: Span,
    expected: Option<TyId>,
}

/// Returns `true` when the receiver read through `Index` must be resolved
/// again through `IndexMut` because the selected method needs an exclusive
/// receiver.
fn needs_exclusive_reindex(place: &ResolvedPlace) -> bool {
    place.projections.iter().any(|projection| {
        matches!(
            projection,
            crate::results::PlaceProjection::CustomIndex { mutable: false, .. }
        )
    })
}

fn user_method_receiver(method: &UserMethod) -> Option<ReceiverKind> {
    match method {
        UserMethod::Concrete { receiver, .. } => Some(*receiver),
        UserMethod::Bound { method, .. } => method.receiver.map(trait_receiver_kind),
    }
}

pub(super) fn trait_receiver_kind(receiver: seal_ty::TraitMethodReceiver) -> ReceiverKind {
    match receiver.reference {
        None => ReceiverKind::Value,
        Some(RefKind::Shared) => ReceiverKind::Shared,
        Some(RefKind::Exclusive) => ReceiverKind::Exclusive,
    }
}

struct Resolution {
    id: MethodId,
    def: &'static MethodDef,
    receiver_ty: TyId,
    form: ReceiverForm,
    derefs: usize,
    array_to_slice: bool,
    /// The scalar type for scalar owners, or the element type for sequences.
    element_ty: TyId,
}
