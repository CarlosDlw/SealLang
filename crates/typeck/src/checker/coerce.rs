//! Implicit coercions applied at expected-type boundaries.
//!
//! Two coercions exist:
//!
//! - `*S` becomes `*dyn Trait` when `S` implements the trait, and `*mut S`
//!   becomes `*mut dyn Trait` under the same condition;
//! - a safe `func(...)` becomes an `unsafe func(...)` with the same signature.
//!
//! The source and target reference kinds must match. A trait-object coercion is
//! recorded on the expression so MIR and monomorphization consume the decision
//! instead of repeating proof search. Function-pointer safety is a property of
//! the same address, so it needs no MIR operation.

use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_ty::{TraitRef, TyKind};

use super::Checker;
use super::PlaceMode;
use super::flow::Flow;
use super::trait_solver::Proof;
use crate::results::Coercion;

impl Checker<'_> {
    /// Checks `expr` against `expected`, applying a trait-object coercion when
    /// the natural source type differs only by pointer unsizing.
    ///
    /// Returns the expression's effective type: the expected type after a
    /// successful coercion, or the natural type when no coercion applies.
    pub(super) fn check_expr_against(
        &mut self,
        expr: HirExprId,
        expected: seal_ty::TyId,
        flow: &mut Flow,
    ) -> seal_ty::TyId {
        self.check_expr_in_mode(expr, expected, flow, PlaceMode::Read)
    }

    /// Checks `expr` against `expected` as a value that is read, not moved.
    ///
    /// An equality operand may be a non-`Copy` value reached through a
    /// reference or stored in a static; the comparison only reads it, so owning
    /// that storage is not required.
    pub(super) fn check_expr_read(
        &mut self,
        expr: HirExprId,
        expected: seal_ty::TyId,
        flow: &mut Flow,
    ) -> seal_ty::TyId {
        self.check_expr_in_mode(expr, expected, flow, PlaceMode::Borrow)
    }

    fn check_expr_in_mode(
        &mut self,
        expr: HirExprId,
        expected: seal_ty::TyId,
        flow: &mut Flow,
        mode: PlaceMode,
    ) -> seal_ty::TyId {
        // Both sides meet here, so this is where a projection becomes the type it
        // names. Normalizing the expected type first lets inference see the
        // concrete type, and normalizing the found type makes a call whose result
        // is an associated type comparable with a concrete annotation.
        let span = self.hir.expr(expr).span;
        let expected = self.normalize_and_check(expected, span);
        let found = self.infer_expr_mode(expr, Some(expected), flow, mode);
        let found = self.normalize_and_check(found, span);
        if self.is_compatible(expected, found) {
            return found;
        }

        match self.coerce_to_fn_trait(expr, found, expected) {
            Ok(true) => {
                // The value keeps its closure or pointer type; the bound only
                // constrains how the generic parameter may be used.
                self.results.record_expr(expr, found);
                found
            }
            Err(()) => {
                self.results.record_expr(expr, self.error_ty());
                self.error_ty()
            }
            Ok(false) => self.check_expr_after_fn_trait(expr, found, expected),
        }
    }

    fn check_expr_after_fn_trait(
        &mut self,
        expr: HirExprId,
        found: seal_ty::TyId,
        expected: seal_ty::TyId,
    ) -> seal_ty::TyId {
        if let Some(pointee) = self.custom_dst_pointee(expected) {
            return self.coerce_to_custom_dst(expr, found, expected, pointee);
        }
        match self.coerce_to_trait_object(expr, found, expected) {
            Ok(true) => {
                self.results.record_coercion(
                    expr,
                    Coercion::TraitObject {
                        source: found,
                        target: expected,
                    },
                );
                self.results.record_expr(expr, expected);
                expected
            }
            Ok(false) => match self.coerce_to_closure_pointer(expr, found, expected) {
                Ok(true) => {
                    let closure = self
                        .closure_of_ty(found)
                        .expect("a closure-pointer coercion has a closure source");
                    self.results.record_coercion(
                        expr,
                        Coercion::ClosureToFnPtr {
                            closure,
                            target: expected,
                        },
                    );
                    self.results.record_expr(expr, expected);
                    expected
                }
                Ok(false) => match self.coerce_to_function_pointer(expr, found, expected) {
                    Ok(true) => {
                        // The address is the same value; only the signature it
                        // may be called with changed, so no MIR rvalue is needed.
                        self.results.record_expr(expr, expected);
                        expected
                    }
                    Ok(false) => {
                        let span = self.hir.expr(expr).span;
                        self.mismatch(span, expected, found);
                        found
                    }
                    Err(()) => {
                        self.results.record_expr(expr, self.error_ty());
                        self.error_ty()
                    }
                },
                Err(()) => {
                    self.results.record_expr(expr, self.error_ty());
                    self.error_ty()
                }
            },
            Err(()) => {
                self.results.record_expr(expr, self.error_ty());
                self.error_ty()
            }
        }
    }

    /// Attempts to coerce `source` to `target`.
    ///
    /// `Ok(false)` means the target is not a trait-object pointer, so ordinary
    /// type equality applies. `Err(())` means the target is a trait-object
    /// pointer and the conversion was rejected with a diagnostic.
    fn coerce_to_trait_object(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) -> Result<bool, ()> {
        let tcx = self.hir.ty_ctxt();
        let Some((target_kind, target_pointee)) = tcx.ref_parts(target) else {
            return Ok(false);
        };
        let TyKind::Dyn {
            trait_def,
            args,
            bindings,
        } = tcx.kind(target_pointee)
        else {
            return Ok(false);
        };

        let span = self.hir.expr(expr).span;
        let Some((source_kind, source_pointee)) = tcx.ref_parts(source) else {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to the trait-object pointer `{}`",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("a trait-object coercion requires a pointer to a concrete value")
            .emit();
            return Err(());
        };

        if matches!(tcx.kind(source_pointee), TyKind::Dyn { .. }) {
            self.error(
                codes::E3047,
                span,
                "cannot coerce one trait-object pointer to another",
            )
            .help("trait-object upcasting is not supported; use the principal trait's object")
            .emit();
            return Err(());
        }
        if source_kind != target_kind {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to `{}` because the reference kinds differ",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("reborrow the pointer explicitly, as in `&*pointer`, to share a `*mut` value")
            .emit();
            return Err(());
        }
        if !self.is_sized(source_pointee) {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` because its pointee is unsized",
                    self.ty_text(source)
                ),
            )
            .help("only a pointer to a sized concrete value can become a trait object")
            .emit();
            return Err(());
        }

        // The object's bindings are part of its type, so the coercion proves the
        // goal the object states, not only that the trait is implemented. A
        // different definition for a bound associated type is `E3131`, reported
        // while the projection is normalized.
        let goal = TraitRef::new(trait_def, source_pointee, args).with_bindings(bindings);
        match self.prove_trait(goal) {
            Proof::Proven => {
                let checked = self.normalize_and_check(target_pointee, span);
                if self.is_error(checked) {
                    return Err(());
                }
                if !self.verify_object_bindings(source_pointee, target_pointee, span) {
                    return Err(());
                }
                Ok(true)
            }
            Proof::Missing => {
                // Distinguish "does not implement the trait" from "implements it
                // with another associated type". The bare goal proves the first
                // case is not what happened, and the binding check then names the
                // type the implementation chose.
                let bare = TraitRef::new(trait_def, source_pointee, args);
                if self.hir.ty_ctxt().bindings_entries(bindings).is_empty()
                    || self.prove_trait(bare) != Proof::Proven
                {
                    self.report_missing_trait_object_impl(span, source_pointee, target_pointee);
                    return Err(());
                }
                self.verify_object_bindings(source_pointee, target_pointee, span);
                Err(())
            }
            Proof::Ambiguous => {
                self.report_ambiguous_trait_object_impl(span, source_pointee, target_pointee);
                Err(())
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
                Err(())
            }
        }
    }

    /// Proves that the source's implementation chooses every bound type.
    ///
    /// The object records which type each associated type is. An implementation
    /// that chooses another type would make the object's methods read the wrong
    /// type, so the coercion is rejected with `E3131` before any vtable exists.
    /// Supertrait bindings are checked through the same object references
    /// `dyn_trait_refs` already substitutes.
    fn verify_object_bindings(
        &mut self,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) -> bool {
        let tcx = self.hir.ty_ctxt();
        let checks: Vec<(
            seal_def::DefId,
            seal_ty::TyId,
            seal_ty::SubstsId,
            seal_def::DefId,
        )> = tcx
            .dyn_trait_refs(target)
            .into_iter()
            .flat_map(|trait_ref| {
                tcx.bindings_entries(trait_ref.bindings).into_iter().map(
                    move |(assoc, expected)| (assoc, expected, trait_ref.args, trait_ref.trait_def),
                )
            })
            .collect();
        for (assoc, expected, args, trait_def) in checks {
            let projection = tcx.projection_ty(assoc, source, args);
            let selected = self.hir.ty_ctxt().normalize(projection, &self.env).ty;
            let expected = self.hir.ty_ctxt().normalize(expected, &self.env).ty;
            if selected == expected {
                continue;
            }
            let trait_name = self.def_name(trait_def).to_owned();
            let assoc_name = self
                .hir
                .ty_ctxt()
                .assoc_type_def(assoc)
                .map(|declaration| self.def_name(declaration.def).to_owned())
                .unwrap_or_else(|| "the associated type".to_owned());
            let selected_text = self.ty_text(selected);
            let expected_text = self.ty_text(expected);
            let source_text = self.ty_text(source);
            self.error(
                codes::E3131,
                span,
                format!(
                    "`{trait_name}::{assoc_name}` is `{selected_text}` for `{source_text}`, but the trait object requires `{expected_text}`"
                ),
            )
            .help("bind the type the implementation chooses, or change the implementation")
            .emit();
            return false;
        }
        true
    }

    /// Attempts to coerce a closure without captures to a function pointer.
    ///
    /// `Ok(false)` means the source is not a closure, so another coercion or
    /// ordinary equality applies. `Err(())` means the source is a closure but
    /// cannot become the target pointer, and a diagnostic was reported.
    fn coerce_to_closure_pointer(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) -> Result<bool, ()> {
        let Some(closure) = self.closure_of_ty(source) else {
            return Ok(false);
        };
        let Some(target_def) = self.hir.ty_ctxt().fn_ptr_parts(target) else {
            return Ok(false);
        };
        let Some(info) = self.results.closure_info(closure).cloned() else {
            return Ok(false);
        };
        let span = self.hir.expr(expr).span;
        if !info.captures.is_empty() {
            self.error(
                codes::E3098,
                span,
                format!(
                    "this closure captures {} value(s), so it cannot become a function pointer",
                    info.captures.len()
                ),
            )
            .help(
                "use a closure without captures, or take the captured values as parameters instead",
            )
            .emit();
            return Err(());
        }

        let params: Vec<seal_ty::TyId> = info
            .signature
            .params
            .iter()
            .map(|ty| self.resolve_deep(*ty))
            .collect();
        let ret = self.resolve_deep(info.signature.ret);
        if params != target_def.params || ret != target_def.ret {
            // The closure body already reported the signature mismatch with
            // `E3094` when the same expected type supplied its signature.
            return Err(());
        }
        Ok(true)
    }

    /// Attempts to coerce one Seal function pointer to another.
    ///
    /// `Ok(false)` means the target is not a function pointer, so ordinary
    /// equality applies. `Err(())` means the conversion was rejected with
    /// `E3098`. Only the safety qualifier may change: the parameters and the
    /// result must be identical, and a safe pointer may become `unsafe`.
    fn coerce_to_function_pointer(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) -> Result<bool, ()> {
        let tcx = self.hir.ty_ctxt();
        let Some(target_def) = tcx.fn_ptr_parts(target) else {
            return Ok(false);
        };
        let Some(source_def) = tcx.fn_ptr_parts(source) else {
            return Ok(false);
        };
        if source_def.matches(&target_def)
            || (source_def.params == target_def.params
                && source_def.ret == target_def.ret
                && !source_def.is_unsafe
                && target_def.is_unsafe)
        {
            return Ok(true);
        }

        let span = self.hir.expr(expr).span;
        let (message, help) = if source_def.is_unsafe && !target_def.is_unsafe {
            (
                "cannot drop `unsafe` from a function pointer".to_owned(),
                "keep the pointer as `unsafe func(...)`, or call it inside an `unsafe` block",
            )
        } else if source_def.params != target_def.params || source_def.ret != target_def.ret {
            (
                format!(
                    "function pointer signatures differ: expected `{}`, found `{}`",
                    self.ty_text(target),
                    self.ty_text(source)
                ),
                "make the parameter and result types identical",
            )
        } else {
            (
                "this function cannot become the expected function pointer".to_owned(),
                "use a function item with the same signature and safety qualifier",
            )
        };
        self.error(codes::E3098, span, message).help(help).emit();
        Err(())
    }

    /// Returns the pointee of `ty` when it is a legal custom DST.
    fn custom_dst_pointee(&self, ty: seal_ty::TyId) -> Option<seal_ty::TyId> {
        let tcx = self.hir.ty_ctxt();
        let (_, pointee) = tcx.ref_parts(ty)?;
        tcx.is_custom_dst(pointee).then_some(pointee)
    }

    /// Coerces a thin pointer to a sized value into a pointer to a custom DST.
    fn coerce_to_custom_dst(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
        target_pointee: seal_ty::TyId,
    ) -> seal_ty::TyId {
        let span = self.hir.expr(expr).span;
        let Some((source_kind, source_pointee)) = self.hir.ty_ctxt().ref_parts(source) else {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to the custom DST pointer `{}`",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("a custom DST coercion requires a pointer to a sized value")
            .emit();
            return self.error_ty();
        };
        let (target_kind, _) = self
            .hir
            .ty_ctxt()
            .ref_parts(target)
            .expect("a custom DST pointer has pointer parts");
        if source_kind != target_kind {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to `{}` because the reference kinds differ",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("reborrow the pointer explicitly, as in `&*pointer`, to share a `*mut` value")
            .emit();
            return self.error_ty();
        }
        if !self.is_sized(source_pointee) {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` because its pointee is unsized",
                    self.ty_text(source)
                ),
            )
            .help("only a pointer to a sized value can be unsized")
            .emit();
            return self.error_ty();
        }
        let Some(plan) = self
            .hir
            .ty_ctxt()
            .unsize_plan(source_pointee, target_pointee)
        else {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to `{}` because their layouts do not agree",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help(
                "unsizing requires the same struct definition, identical prefix fields, and a legal unsized tail",
            )
            .emit();
            return self.error_ty();
        };
        if !self.prove_unsize_terminal(span, target_pointee, plan.terminal) {
            return self.error_ty();
        }
        self.results
            .record_coercion(expr, Coercion::Unsized { source, target });
        self.results.record_expr(expr, target);
        target
    }

    /// Proves the trait obligation of a structural unsizing terminal.
    ///
    /// An `ArrayToSlice` terminal has no obligation. A `ConcreteToDyn` terminal
    /// needs `Concrete: Trait`; this reports the missing, ambiguous, or recursive
    /// proof and returns `false` so the caller can produce the error type.
    pub(super) fn prove_unsize_terminal(
        &mut self,
        span: seal_span::Span,
        target_pointee: seal_ty::TyId,
        terminal: seal_ty::UnsizeTerminal,
    ) -> bool {
        let seal_ty::UnsizeTerminal::ConcreteToDyn { trait_ref, .. } = terminal else {
            return true;
        };
        let target_tail = match self.hir.ty_ctxt().kind(target_pointee) {
            TyKind::Adt { adt, args } => self
                .hir
                .ty_ctxt()
                .unsized_tail(adt, args)
                .map(|tail| tail.field_ty)
                .unwrap_or(target_pointee),
            _ => target_pointee,
        };
        match self.prove_trait(trait_ref) {
            Proof::Proven => true,
            Proof::Missing => {
                self.report_missing_trait_object_impl(span, trait_ref.self_ty, target_tail);
                false
            }
            Proof::Ambiguous => {
                self.report_ambiguous_trait_object_impl(span, trait_ref.self_ty, target_tail);
                false
            }
            Proof::Recursive => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "cannot prove a unique implementation of `{}` for `{}`",
                        self.ty_text(target_tail),
                        self.ty_text(trait_ref.self_ty)
                    ),
                )
                .help("the proof depends on itself; remove the recursive bound")
                .emit();
                false
            }
        }
    }

    pub(super) fn report_missing_trait_object_impl(
        &self,
        span: seal_span::Span,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) {
        self.error(
            codes::E3046,
            span,
            format!(
                "`{}` does not implement `{}`, so it cannot become a trait object",
                self.ty_text(source),
                self.ty_text(target)
            ),
        )
        .help("implement the trait for the concrete type, or use a type that already does")
        .emit();
    }

    pub(super) fn report_ambiguous_trait_object_impl(
        &self,
        span: seal_span::Span,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) {
        self.error(
            codes::E3046,
            span,
            format!(
                "more than one implementation could make `{}` a `{}`",
                self.ty_text(source),
                self.ty_text(target)
            ),
        )
        .help("remove the overlapping implementation, or disambiguate the trait arguments")
        .emit();
    }
}
