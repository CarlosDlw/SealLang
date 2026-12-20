//! Explicit cast checking and diagnostics.
//!
//! `as` converts between numeric types, references and raw pointers, and raw
//! pointers and pointer-sized integers. The classification is owned by
//! [`seal_ty::TyCtxt::cast_kind`]; this module validates the pair, proves the
//! trait implementation for an unsizing cast, reports one precise diagnostic
//! when it is invalid, and records the resulting kind for MIR and code
//! generation.

use seal_error_codes as codes;
use seal_hir::{ExprKind, HirExprId, Res};
use seal_span::Span;
use seal_ty::{CastKind, FnSigId, Instance, RawPtrKind, TraitRef, TyId, TyKind};

use super::trait_solver::Proof;
use crate::results::Coercion;

use super::Checker;
use super::flow::Flow;

impl Checker<'_> {
    /// Checks `operand as ty`, returning the target type on success.
    ///
    /// The operand is inferred without the target as an expected type, so
    /// `1 as u8` first types `1` as `i32` and then casts it, instead of
    /// treating the literal as a `u8` that must fit.
    pub(super) fn check_cast(
        &mut self,
        expr: HirExprId,
        operand: HirExprId,
        ty: TyId,
        as_span: Span,
        target_span: Span,
        flow: &mut Flow,
    ) -> TyId {
        let target = self.resolve_deep(ty);
        if let Some(definition) = self.hir.ty_ctxt().fn_ptr_parts(target) {
            return self.check_function_pointer_cast(
                operand,
                target,
                &definition,
                (as_span, target_span),
                flow,
            );
        }
        if let Some((pointer_kind, signature)) = self.function_pointer_target(target) {
            if pointer_kind.is_mut() {
                self.error(
                    codes::E3089,
                    target_span,
                    "a C function pointer cannot be `mut`",
                )
                .help("remove `mut`; function pointers are read-only")
                .emit();
                return self.error_ty();
            }
            if let ExprKind::Path { res, .. } = self.body().expr(operand).kind.clone() {
                match res {
                    Res::Function(function) | Res::AssociatedFunction { function, .. } => {
                        return self.check_function_address_cast(
                            expr,
                            operand,
                            (function, signature),
                            target,
                            (as_span, target_span),
                        );
                    }
                    Res::TraitFunction { .. } | Res::InferredTraitFunction { .. } => {
                        self.error(
                            codes::E3089,
                            as_span.cover(target_span),
                            "a trait method cannot become a C function pointer",
                        )
                        .help("convert a concrete function with no receiver instead")
                        .emit();
                        return self.error_ty();
                    }
                    _ => {}
                }
            }
        }

        let source = self.infer_expr(operand, None, flow);
        let source = self.resolve_deep(source);
        if self.is_error(source) || self.is_error(target) {
            return self.error_ty();
        }

        if let TyKind::Param(param) = self.hir.ty_ctxt().kind(source) {
            let name = self
                .interner
                .resolve(self.hir.ty_ctxt().param_data(param).name);
            self.error(
                codes::E3049,
                self.body().expr(operand).span,
                format!(
                    "cannot cast type parameter `{name}` to `{}`",
                    self.ty_text(target)
                ),
            )
            .secondary(
                as_span.cover(target_span),
                "the cast must name a concrete numeric conversion",
            )
            .help(
                "Seal has no numeric-bound trait, so a cast on a type parameter \
                 cannot select an integer or floating-point conversion",
            )
            .emit();
            return self.error_ty();
        }

        if let TyKind::Param(param) = self.hir.ty_ctxt().kind(target) {
            let name = self
                .interner
                .resolve(self.hir.ty_ctxt().param_data(param).name);
            self.error(
                codes::E3049,
                target_span,
                format!(
                    "cannot cast `{}` to type parameter `{name}`",
                    self.ty_text(source)
                ),
            )
            .secondary(
                as_span.cover(target_span),
                "the target type is generic, not a numeric type",
            )
            .help(
                "Seal has no numeric-bound trait, so a cast to a type parameter \
                 cannot select an integer or floating-point conversion",
            )
            .emit();
            return self.error_ty();
        }

        if let Some(result) =
            self.check_explicit_custom_dst_cast(expr, source, target, as_span.cover(target_span))
        {
            return result;
        }

        let Some(kind) = self.hir.ty_ctxt().cast_kind(source, target) else {
            // Only the integer conversions get their own dependent-metadata
            // diagnostic: whether the pointer is thin or fat decides if the
            // integer can hold it. Every other invalid pointer cast keeps the
            // established `E3074`, including a thin/fat change and a cast that
            // would strengthen a shared reference to a mutable pointer.
            match (
                self.hir.ty_ctxt().kind(source),
                self.hir.ty_ctxt().kind(target),
            ) {
                (
                    TyKind::RawPtr { pointee, .. },
                    TyKind::Uint(seal_ty::UintTy::Usize) | TyKind::Int(seal_ty::IntTy::Isize),
                )
                | (
                    TyKind::Uint(seal_ty::UintTy::Usize) | TyKind::Int(seal_ty::IntTy::Isize),
                    TyKind::RawPtr { pointee, .. },
                ) if self.is_dependent_pointee(pointee) => {
                    self.report_dependent_metadata(
                        as_span.cover(target_span),
                        pointee,
                        "this cast",
                    );
                }
                _ => {
                    self.report_invalid_cast(source, target, operand, as_span, target_span);
                }
            }
            return self.error_ty();
        };
        if matches!(kind, CastKind::RefToRaw { .. })
            && self.unsizes_to_raw_trait_object(source, target)
            && !self.check_raw_trait_object(source, target, as_span.cover(target_span))
        {
            return self.error_ty();
        }
        if self.function_pointer_target(target).is_some() {
            self.require_unsafe_function_pointer(as_span.cover(target_span));
        }
        self.record_cast(expr, kind);
        target
    }

    /// Checks an explicit cast that structurally unsizes a pointer.
    ///
    /// This runs before the primitive cast table because the conversion is not
    /// a metadata-preserving raw cast: the target gains a length or vtable
    /// word. It accepts reference-to-raw and raw-to-raw, matching the explicit
    /// cast boundary; reference-to-reference unsizing remains implicit.
    fn check_explicit_custom_dst_cast(
        &mut self,
        expr: HirExprId,
        source: TyId,
        target: TyId,
        span: Span,
    ) -> Option<TyId> {
        let target_pointee = match self.hir.ty_ctxt().kind(target) {
            TyKind::RawPtr { pointee, .. } => pointee,
            _ => return None,
        };
        if !self.hir.ty_ctxt().is_custom_dst(target_pointee) {
            return None;
        }
        let (source_pointee, source_is_shared, source_is_raw) =
            match self.hir.ty_ctxt().kind(source) {
                TyKind::Ref {
                    kind: seal_ty::RefKind::Shared,
                    pointee,
                    ..
                } => (pointee, true, false),
                TyKind::Ref { pointee, .. } => (pointee, false, false),
                TyKind::RawPtr { pointee, .. } => (pointee, false, true),
                _ => {
                    self.error(
                        codes::E3047,
                        span,
                        format!(
                            "cannot cast `{}` to the custom DST pointer `{}`",
                            self.ty_text(source),
                            self.ty_text(target)
                        ),
                    )
                    .help("a custom DST cast requires a pointer to a sized value")
                    .emit();
                    return Some(self.error_ty());
                }
            };
        if !self.is_sized(source_pointee) {
            return None;
        }
        let plan = self
            .hir
            .ty_ctxt()
            .unsize_plan(source_pointee, target_pointee)?;
        let target_mutable = matches!(
            self.hir.ty_ctxt().kind(target),
            TyKind::RawPtr {
                kind: seal_ty::RawPtrKind::Mut,
                ..
            }
        );
        if source_is_shared && target_mutable {
            self.error(
                codes::E3047,
                span,
                "a shared reference cannot become a mutable raw pointer",
            )
            .help("start from `&mut` or a mutable raw pointer")
            .emit();
            return Some(self.error_ty());
        }
        if !self.prove_unsize_terminal(span, target_pointee, plan.terminal) {
            return Some(self.error_ty());
        }
        let kind = if source_is_raw {
            CastKind::RawToRaw
        } else {
            CastKind::RefToRaw {
                mutable: target_mutable,
            }
        };
        self.record_cast(expr, kind);
        self.record_coercion(expr, Coercion::Unsized { source, target });
        Some(target)
    }

    /// Checks `operand as func(...)`.
    ///
    /// The operand must already be a Seal function pointer: a function item, a
    /// binding, or another pointer type. The conversion follows the same rule
    /// as an implicit coercion — identical parameters and result — and only the
    /// safety qualifier may strengthen from `func` to `unsafe func`. The
    /// address itself is unchanged, so MIR lowers the cast as a copy.
    fn check_function_pointer_cast(
        &mut self,
        operand: HirExprId,
        target: TyId,
        definition: &seal_ty::FnPtrDef,
        (as_span, target_span): (Span, Span),
        flow: &mut Flow,
    ) -> TyId {
        let source = self.infer_expr(operand, None, flow);
        let source = self.resolve_deep(source);
        if self.is_error(source) {
            return self.error_ty();
        }
        let Some(source_definition) = self.hir.ty_ctxt().fn_ptr_parts(source) else {
            self.error(
                codes::E3098,
                as_span.cover(target_span),
                format!(
                    "cannot cast `{}` to the function pointer type `{}`",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help(
                "only a function item or another function pointer becomes a Seal function pointer",
            )
            .emit();
            return self.error_ty();
        };
        if source_definition.matches(definition)
            || (source_definition.params == definition.params
                && source_definition.ret == definition.ret
                && !source_definition.is_unsafe
                && definition.is_unsafe)
        {
            return target;
        }
        let (message, help) = if source_definition.is_unsafe && !definition.is_unsafe {
            (
                "cannot drop `unsafe` from a function pointer".to_owned(),
                "keep the pointer as `unsafe func(...)`, or call it inside an `unsafe` block",
            )
        } else {
            (
                format!(
                    "function pointer signatures differ: expected `{}`, found `{}`",
                    self.ty_text(target),
                    self.ty_text(source)
                ),
                "make the parameter and result types identical",
            )
        };
        self.error(codes::E3098, as_span.cover(target_span), message)
            .secondary(
                self.body().expr(operand).span,
                format!("operand has type `{}`", self.ty_text(source)),
            )
            .help(help)
            .emit();
        self.error_ty()
    }

    /// Returns the pointer kind and signature when `ty` is a C function pointer.
    fn function_pointer_target(&self, ty: TyId) -> Option<(RawPtrKind, FnSigId)> {
        let tcx = self.hir.ty_ctxt();
        let (kind, pointee) = tcx.raw_parts(ty)?;
        Some((kind, tcx.fn_sig_id(pointee)?))
    }

    /// Checks a cast of a function item to a raw C function pointer.
    ///
    /// The source is not inferred as an ordinary value: a function item has no
    /// value type. Its declared signature is instantiated first, then compared
    /// field by field with the target signature. The instantiation is recorded
    /// for code generation, which emits a C-ABI trampoline around the Seal
    /// function so aggregate arguments and results follow the target's ABI.
    fn check_function_address_cast(
        &mut self,
        expr: HirExprId,
        operand: HirExprId,
        (function, signature): (seal_def::DefId, FnSigId),
        target: TyId,
        (as_span, target_span): (Span, Span),
    ) -> TyId {
        self.require_unsafe_function_pointer(as_span.cover(target_span));
        if self.hir.receiver(function).is_some() {
            self.error(
                codes::E3089,
                self.body().expr(operand).span,
                "a method with a receiver cannot become a C function pointer",
            )
            .help("use a function that takes its state through a raw pointer parameter")
            .emit();
            return self.error_ty();
        }

        let explicit = self
            .body()
            .expr_args(operand)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        let explicit_function = self
            .body()
            .expr_function_args(operand)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        let all_generics = self.hir.flattened_generics(function).len();
        let own_generics = self
            .hir
            .generics(function)
            .map_or(0, |generics| generics.params.len());
        let has_explicit = explicit_function
            .as_ref()
            .or(explicit.as_ref())
            .is_some_and(|args| !args.is_empty());
        if all_generics > 0 && (own_generics == 0 || !has_explicit) {
            self.error(
                codes::E3089,
                self.body().expr(operand).span,
                "the address of a generic function needs explicit type arguments",
            )
            .help("write the instantiation before the cast, as in `function::<i32> as ...`")
            .emit();
            return self.error_ty();
        }

        let from_impl = self.impl_of_function(function).is_some();
        let associated_self = self.body().expr_associated_self(operand);
        let (seed, const_seed) = if from_impl {
            match self.associated_seed(
                function,
                explicit.as_deref(),
                None,
                associated_self,
                as_span,
            ) {
                Some(seed) => seed,
                None => return self.error_ty(),
            }
        } else {
            Default::default()
        };
        let explicit_own = explicit_function
            .as_deref()
            .or_else(|| (!from_impl).then_some(explicit.as_deref()).flatten());
        let instantiated =
            self.instantiate_function_with_consts(function, &seed, &const_seed, explicit_own, None);
        let Some((params, ret, substs)) =
            self.finish_function_instantiation(expr, function, instantiated, as_span)
        else {
            return self.error_ty();
        };
        let declared = self.hir.ty_ctxt().fn_sig(signature);
        let variadic = self
            .hir
            .extern_function(function)
            .is_some_and(|declaration| declaration.variadic);
        if declared.params != params || declared.ret != ret || declared.variadic != variadic {
            let declared_text = self.ty_text(target);
            self.error(
                codes::E3089,
                as_span.cover(target_span),
                format!(
                    "the function signature does not match the C function pointer type `{declared_text}`"
                ),
            )
            .secondary(
                self.body().expr(operand).span,
                format!(
                    "the function takes {} parameter(s) and returns `{}`",
                    params.len(),
                    self.ty_text(ret)
                ),
            )
            .help("make the parameter and return types identical, including variadicity")
            .emit();
            return self.error_ty();
        }

        self.record_function_address(expr, Instance::new(function, substs));
        target
    }

    /// Returns `true` when the cast turns a thin reference into a raw trait
    /// object, which needs the trait implementation and vtable proof.
    fn unsizes_to_raw_trait_object(&self, source: TyId, target: TyId) -> bool {
        let tcx = self.hir.ty_ctxt();
        let (
            TyKind::Ref { pointee, .. },
            TyKind::RawPtr {
                pointee: target_pointee,
                ..
            },
        ) = (tcx.kind(source), tcx.kind(target))
        else {
            return false;
        };
        !matches!(tcx.kind(pointee), TyKind::Dyn { .. })
            && matches!(tcx.kind(target_pointee), TyKind::Dyn { .. })
    }

    /// Proves that the source pointee implements the target trait object's
    /// principal trait.
    fn check_raw_trait_object(&mut self, source: TyId, target: TyId, span: Span) -> bool {
        let tcx = self.hir.ty_ctxt();
        let Some((_, source_pointee)) = tcx.ref_parts(source) else {
            return false;
        };
        let Some((_, target_pointee)) = tcx.raw_parts(target) else {
            return false;
        };
        let TyKind::Dyn {
            trait_def, args, ..
        } = tcx.kind(target_pointee)
        else {
            return false;
        };
        if !self.is_sized(source_pointee) {
            self.error(
                codes::E3074,
                span,
                format!(
                    "cannot cast `{}` to the trait-object pointer `{}`",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("a trait object erases a sized concrete value")
            .emit();
            return false;
        }
        let goal = TraitRef::new(trait_def, source_pointee, args);
        match self.prove_trait(goal) {
            Proof::Proven => true,
            Proof::Missing => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "`{}` does not implement `{}`, so it cannot become a trait object",
                        self.ty_text(source_pointee),
                        self.ty_text(target_pointee)
                    ),
                )
                .help("implement the trait for the concrete type, or use a type that already does")
                .emit();
                false
            }
            Proof::Ambiguous => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "more than one implementation could make `{}` a `{}`",
                        self.ty_text(source_pointee),
                        self.ty_text(target_pointee)
                    ),
                )
                .help("remove the overlapping implementation, or disambiguate the trait arguments")
                .emit();
                false
            }
            Proof::Recursive => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "cannot prove a unique implementation of `{}` for `{}`",
                        self.ty_text(target_pointee),
                        self.ty_text(source_pointee)
                    ),
                )
                .help("the proof depends on itself; remove the recursive bound")
                .emit();
                false
            }
        }
    }

    fn report_invalid_cast(
        &self,
        source: TyId,
        target: TyId,
        operand: HirExprId,
        as_span: Span,
        target_span: Span,
    ) {
        let tcx = self.hir.ty_ctxt();
        let involves_raw = matches!(tcx.kind(source), TyKind::RawPtr { .. })
            || matches!(tcx.kind(target), TyKind::RawPtr { .. });
        let (code, help) = if involves_raw {
            (
                codes::E3074,
                "a reference becomes a raw pointer of the same pointee, a raw pointer \
                 changes to another raw pointer with compatible metadata, and only \
                 `usize`/`isize` convert to and from a thin raw pointer",
            )
        } else {
            (
                codes::E3048,
                "`as` only converts between integer and floating-point types; \
                 use `bool.to_i32()` or `char.to_u32()` for those named conversions",
            )
        };
        self.error(
            code,
            as_span.cover(target_span),
            format!(
                "cannot cast `{}` to `{}`",
                self.ty_text(source),
                self.ty_text(target)
            ),
        )
        .secondary(
            self.body().expr(operand).span,
            format!("operand has type `{}`", self.ty_text(source)),
        )
        .secondary(
            target_span,
            format!("target type is `{}`", self.ty_text(target)),
        )
        .help(help)
        .emit();
    }
}
