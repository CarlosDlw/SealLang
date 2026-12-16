//! Implicit coercions applied at expected-type boundaries.
//!
//! Four coercions exist:
//!
//! - `*S` becomes `*dyn Trait` when `S` implements the trait, and `*mut S`
//!   becomes `*mut dyn Trait` under the same condition. The raw-pointer forms
//!   `*raw S` and `*raw mut S` follow the same rule and keep their family;
//! - `*S` becomes a pointer to a custom DST when the structural unsizing rule
//!   accepts the pair;
//! - a reference becomes another reference through `Deref`, optionally ending in
//!   one of the two unsizing conversions above;
//! - a safe `func(...)` becomes an `unsafe func(...)` with the same signature.
//!
//! The source and target pointer families and mutability must match. A trait-object coercion is
//! recorded on the expression so MIR and monomorphization consume the decision
//! instead of repeating proof search. Function-pointer safety is a property of
//! the same address, so it needs no MIR operation.

use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_ty::{RawPtrKind, RefKind, TraitRef, TyKind};

use super::Checker;
use super::PlaceMode;
use super::deref::{DerefResolution, MAX_AUTODEREF_STEPS};
use super::flow::Flow;
use super::trait_solver::Proof;
use crate::results::{Coercion, DerefCoercion, DerefStep};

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
        let span = self.body().expr(expr).span;
        let expected = self.normalize_and_check(expected, span);
        let found = self.infer_expr_mode(expr, Some(expected), flow, mode);
        let found = self.normalize_and_check(found, span);
        if self.is_compatible(expected, found) {
            return found;
        }
        if let Some((tail, _)) = self.const_expr_root
            && expr == tail
            && !self.is_error(found)
            && !self.is_error(expected)
        {
            self.error(
                codes::E3155,
                span,
                format!(
                    "the const expression has type `{}`, expected `{}`",
                    self.ty_text(found),
                    self.ty_text(expected)
                ),
            )
            .emit();
            self.record_expr(expr, self.error_ty());
            return self.error_ty();
        }

        match self.coerce_to_fn_trait(expr, found, expected) {
            Ok(true) => {
                // The value keeps its closure or pointer type; the bound only
                // constrains how the generic parameter may be used.
                self.record_expr(expr, found);
                found
            }
            Err(()) => {
                self.record_expr(expr, self.error_ty());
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
        match self.coerce_deref(expr, found, expected) {
            Ok(true) => {
                self.record_expr(expr, expected);
                return expected;
            }
            Err(()) => {
                self.record_expr(expr, self.error_ty());
                return self.error_ty();
            }
            Ok(false) => {}
        }
        if self.custom_dst_pointee(expected).is_some() {
            return self.coerce_to_custom_dst(expr, found, expected);
        }
        match self.coerce_to_trait_object(expr, found, expected) {
            Ok(true) => {
                self.record_expr(expr, expected);
                expected
            }
            Err(()) => {
                self.record_expr(expr, self.error_ty());
                self.error_ty()
            }
            Ok(false) => match self.coerce_owning_wrapper(expr, found, expected) {
                Ok(true) => {
                    self.record_expr(expr, expected);
                    expected
                }
                Err(()) => {
                    self.record_expr(expr, self.error_ty());
                    self.error_ty()
                }
                Ok(false) => self.finish_non_owning_coercion(expr, found, expected),
            },
        }
    }

    /// Tries the conversions that do not change a value's representation.
    fn finish_non_owning_coercion(
        &mut self,
        expr: HirExprId,
        found: seal_ty::TyId,
        expected: seal_ty::TyId,
    ) -> seal_ty::TyId {
        match self.coerce_to_closure_pointer(expr, found, expected) {
            Ok(true) => {
                let closure = self
                    .closure_of_ty(found)
                    .expect("a closure-pointer coercion has a closure source");
                self.record_coercion(
                    expr,
                    Coercion::ClosureToFnPtr {
                        closure,
                        target: expected,
                    },
                );
                self.record_expr(expr, expected);
                expected
            }
            Ok(false) => match self.coerce_to_function_pointer(expr, found, expected) {
                Ok(true) => {
                    // The address is the same value; only the signature it may
                    // be called with changed, so no MIR rvalue is needed.
                    self.record_expr(expr, expected);
                    expected
                }
                Ok(false) => {
                    let span = self.body().expr(expr).span;
                    self.mismatch(span, expected, found);
                    found
                }
                Err(()) => {
                    self.record_expr(expr, self.error_ty());
                    self.error_ty()
                }
            },
            Err(()) => {
                self.record_expr(expr, self.error_ty());
                self.error_ty()
            }
        }
    }

    /// Attempts a reference-to-reference deref coercion.
    ///
    /// `Ok(true)` means the chain was found, proved, and recorded. `Ok(false)`
    /// means no chain applies, so the other coercions or the ordinary mismatch
    /// decide the pair. `Err(())` means a cycle or limit was reported.
    ///
    /// Every layer must have the target's reference kind. A source pointee that
    /// the direct unsizing coercion already accepts keeps that shorter path, so
    /// an implementor of the object trait wins over its `Deref` target.
    fn coerce_deref(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) -> Result<bool, ()> {
        let span = self.body().expr(expr).span;
        let (source_kind, source_pointee, target_kind, target_pointee) = {
            let tcx = self.hir.ty_ctxt();
            let (Some((source_kind, source_pointee)), Some((target_kind, target_pointee))) =
                (tcx.ref_parts(source), tcx.ref_parts(target))
            else {
                return Ok(false);
            };
            (source_kind, source_pointee, target_kind, target_pointee)
        };
        if source_kind != target_kind || self.direct_unsize_applies(source, target) {
            return Ok(false);
        }

        let mut current = self.resolve_deep(source_pointee);
        let mut steps = Vec::new();
        let mut seen = vec![current];
        let mut protocol = false;
        loop {
            if !steps.is_empty() && current == target_pointee {
                return self.finish_deref_coercion(
                    expr,
                    DerefCoercion {
                        source,
                        intermediate: self.hir.ty_ctxt().ref_ty_with(target_kind, current),
                        target,
                        steps,
                        unsize: None,
                    },
                    protocol,
                    span,
                );
            }
            if !steps.is_empty() && self.can_unsize_now(current, target) {
                let intermediate = self.hir.ty_ctxt().ref_ty_with(target_kind, current);
                if let Some(unsize) = self.plan_deref_unsize(intermediate, target, span)? {
                    return self.finish_deref_coercion(
                        expr,
                        DerefCoercion {
                            source,
                            intermediate,
                            target,
                            steps,
                            unsize: Some(unsize),
                        },
                        protocol,
                        span,
                    );
                }
            }
            if steps.len() >= MAX_AUTODEREF_STEPS {
                self.report_coercion_limit(source, source_pointee, &steps, target, span);
                return Err(());
            }
            let layer = match self.hir.ty_ctxt().kind(current) {
                TyKind::Ref { kind, pointee, .. } => Some((kind, pointee)),
                _ => None,
            };
            if let Some((kind, pointee)) = layer {
                if kind != target_kind {
                    return Ok(false);
                }
                let pointee = self.resolve_deep(pointee);
                if seen.contains(&pointee) {
                    self.report_coercion_cycle(source, source_pointee, &steps, target, span);
                    return Err(());
                }
                seen.push(pointee);
                steps.push(DerefStep::Ref { kind });
                current = pointee;
                continue;
            }
            match self.resolve_deref(current, target_kind == RefKind::Exclusive, span) {
                DerefResolution::Found(resolved) => {
                    let next = self.resolve_deep(resolved.target);
                    if seen.contains(&next) {
                        self.report_coercion_cycle(source, source_pointee, &steps, target, span);
                        return Err(());
                    }
                    seen.push(next);
                    protocol = true;
                    steps.push(DerefStep::Protocol(resolved.call));
                    current = next;
                }
                DerefResolution::Missing => {
                    // The chain ends here. Give the unsizing rules the chance to
                    // name why this pointee cannot become the target, such as a
                    // missing trait implementation.
                    if !steps.is_empty()
                        && (self.custom_dst_pointee(target).is_some()
                            || matches!(
                                self.hir.ty_ctxt().kind(target_pointee),
                                TyKind::Dyn { .. }
                            ))
                    {
                        let intermediate = self.hir.ty_ctxt().ref_ty_with(target_kind, current);
                        if let Some(unsize) = self.plan_deref_unsize(intermediate, target, span)? {
                            return self.finish_deref_coercion(
                                expr,
                                DerefCoercion {
                                    source,
                                    intermediate,
                                    target,
                                    steps,
                                    unsize: Some(unsize),
                                },
                                protocol,
                                span,
                            );
                        }
                    }
                    return Ok(false);
                }
                DerefResolution::Failed => return Err(()),
            }
        }
    }

    /// Records one complete deref coercion and reports a const-context use.
    fn finish_deref_coercion(
        &mut self,
        expr: HirExprId,
        coercion: DerefCoercion,
        protocol: bool,
        span: seal_span::Span,
    ) -> Result<bool, ()> {
        if protocol {
            self.report_const_protocol(span);
        }
        self.record_deref_coercion(expr, coercion);
        Ok(true)
    }

    /// Returns `true` when the current pointee is the first layer the unsizing
    /// rules accept, so the search must stop instead of following `Deref`.
    fn can_unsize_now(&mut self, current: seal_ty::TyId, target: seal_ty::TyId) -> bool {
        let target_pointee = match self.hir.ty_ctxt().ref_parts(target) {
            Some((_, pointee)) => pointee,
            None => return false,
        };
        let target_dyn = match self.hir.ty_ctxt().kind(target_pointee) {
            TyKind::Dyn {
                trait_def, args, ..
            } => Some((trait_def, args)),
            _ => None,
        };
        if let Some((trait_def, args)) = target_dyn {
            if matches!(self.hir.ty_ctxt().kind(current), TyKind::Dyn { .. }) {
                return false;
            }
            if !self.is_sized(current) {
                return false;
            }
            return self.prove_trait(TraitRef::new(trait_def, current, args)) == Proof::Proven;
        }
        self.hir.ty_ctxt().is_custom_dst(target_pointee)
            && self.is_sized(current)
            && self
                .hir
                .ty_ctxt()
                .unsize_plan(current, target_pointee)
                .is_some()
    }

    /// Returns `true` when the direct unsizing coercion already accepts the pair.
    ///
    /// The check is silent: it only decides precedence. The existing path then
    /// performs the proof and reports its specific diagnostics.
    fn direct_unsize_applies(&mut self, source: seal_ty::TyId, target: seal_ty::TyId) -> bool {
        let (source_kind, source_pointee, target_kind, target_pointee) = {
            let (Some((source_kind, source_pointee)), Some((target_kind, target_pointee))) =
                (self.coercion_pointer(source), self.coercion_pointer(target))
            else {
                return false;
            };
            (source_kind, source_pointee, target_kind, target_pointee)
        };
        if source_kind != target_kind {
            return false;
        }
        let target_dyn = match self.hir.ty_ctxt().kind(target_pointee) {
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                ..
            } => Some((trait_def, args, bindings)),
            _ => None,
        };
        if let Some((trait_def, args, bindings)) = target_dyn {
            if matches!(self.hir.ty_ctxt().kind(source_pointee), TyKind::Dyn { .. })
                || !self.is_sized(source_pointee)
            {
                return true;
            }
            let goal = self.principal_object_goal(trait_def, source_pointee, args, bindings);
            return self.prove_trait(goal) == Proof::Proven;
        }
        self.hir.ty_ctxt().is_custom_dst(target_pointee)
            && self.is_sized(source_pointee)
            && self
                .hir
                .ty_ctxt()
                .unsize_plan(source_pointee, target_pointee)
                .is_some()
    }

    /// Plans the final unsize of a deref coercion.
    ///
    /// The intermediate reference is the last reference the chain produces. The
    /// conversion reuses the custom-DST and trait-object rules, in that order.
    fn plan_deref_unsize(
        &mut self,
        intermediate: seal_ty::TyId,
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) -> Result<Option<Coercion>, ()> {
        if self.custom_dst_pointee(target).is_some() {
            return if self.plan_custom_dst(intermediate, target, span)? {
                Ok(Some(Coercion::Unsized {
                    source: intermediate,
                    target,
                }))
            } else {
                Ok(None)
            };
        }
        if self.plan_trait_object(intermediate, target, span)? {
            Ok(Some(Coercion::TraitObject {
                source: intermediate,
                target,
            }))
        } else {
            Ok(None)
        }
    }

    /// Reports a deref coercion chain that repeats a type.
    fn report_coercion_cycle(
        &self,
        source: seal_ty::TyId,
        base: seal_ty::TyId,
        steps: &[DerefStep],
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` does not terminate while coercing `{}` to `{}`",
                self.deref_chain_text(base, steps),
                self.ty_text(source),
                self.ty_text(target)
            ),
        )
        .help(
            "make `Target` reach a different type, or dereference explicitly at the intended step",
        )
        .emit();
    }

    /// Reports a deref coercion chain longer than the autoderef limit.
    fn report_coercion_limit(
        &self,
        source: seal_ty::TyId,
        base: seal_ty::TyId,
        steps: &[DerefStep],
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` exceeds {MAX_AUTODEREF_STEPS} steps while coercing `{}` to `{}`",
                self.deref_chain_text(base, steps),
                self.ty_text(source),
                self.ty_text(target)
            ),
        )
        .help("make `Target` reach the final type in fewer steps, or dereference explicitly")
        .emit();
    }

    /// Attempts to coerce `source` to `target` and records the conversion.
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
        let span = self.body().expr(expr).span;
        if self.plan_trait_object(source, target, span)? {
            self.record_coercion(expr, Coercion::TraitObject { source, target });
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Returns the pointer family and pointee of `ty` for a direct coercion.
    ///
    /// The helper exists so the trait-object path treats checked references and
    /// raw pointers uniformly without widening the public type context API.
    fn coercion_pointer(&self, ty: seal_ty::TyId) -> Option<(PointerFamily, seal_ty::TyId)> {
        pointer_family(self.hir.ty_ctxt(), ty)
    }

    /// Decides and proves a trait-object coercion without recording it.
    ///
    /// `Ok(false)` means the target is not a trait-object pointer.
    fn plan_trait_object(
        &mut self,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) -> Result<bool, ()> {
        let tcx = self.hir.ty_ctxt();
        let Some((target_kind, target_pointee)) = self.coercion_pointer(target) else {
            return Ok(false);
        };
        let TyKind::Dyn {
            trait_def,
            args,
            bindings,
            ..
        } = tcx.kind(target_pointee)
        else {
            return Ok(false);
        };

        let Some((source_kind, source_pointee)) = self.coercion_pointer(source) else {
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
                    "cannot coerce `{}` to `{}` because the pointer kinds differ",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help(
                "keep the same pointer family and mutability, or reborrow explicitly as in `&*pointer`",
            )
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
            .help(
                "only a pointer to a sized concrete value can become a trait object; a `?Sized` pointee has no vtable to attach",
            )
            .emit();
            return Err(());
        }

        // The object's bindings are part of its type, so the coercion proves the
        // goal the object states, not only that the trait is implemented. A
        // supertrait's associated type is bound on the object but belongs to the
        // supertrait, so the principal goal carries only the bindings its own
        // declaration owns; the supertrait bindings are checked separately below.
        let goal = self.principal_object_goal(trait_def, source_pointee, args, bindings);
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

    /// Builds the principal goal of a trait-object coercion.
    ///
    /// An object stores every associated-type binding on its principal trait
    /// reference. A binding declared by a supertrait is not part of the
    /// principal trait's goal: the implementation supplies it through the
    /// supertrait. Keeping such a binding in the goal would demand that the
    /// implementation itself define the supertrait's associated type, which the
    /// language does not allow. The remaining bindings are verified against the
    /// object after the principal goal proves.
    fn principal_object_goal(
        &self,
        trait_def: seal_def::DefId,
        self_ty: seal_ty::TyId,
        args: seal_ty::SubstsId,
        bindings: seal_ty::BindingsId,
    ) -> TraitRef {
        let tcx = self.hir.ty_ctxt();
        let entries: Vec<(seal_def::DefId, seal_ty::TyId)> = tcx
            .bindings_entries(bindings)
            .into_iter()
            .filter(|(assoc, _)| tcx.assoc_type_trait(*assoc) == Some(trait_def))
            .collect();
        let bindings = if entries.is_empty() {
            seal_ty::BindingsId::EMPTY
        } else {
            tcx.bindings(&entries)
        };
        TraitRef::new(trait_def, self_ty, args).with_bindings(bindings)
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
            let selected = self
                .hir
                .ty_ctxt()
                .normalize_with_const(projection, &self.env, self.evaluator)
                .ty;
            let expected = self
                .hir
                .ty_ctxt()
                .normalize_with_const(expected, &self.env, self.evaluator)
                .ty;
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
        let span = self.body().expr(expr).span;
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

        let span = self.body().expr(expr).span;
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
    ) -> seal_ty::TyId {
        let span = self.body().expr(expr).span;
        match self.plan_custom_dst(source, target, span) {
            Ok(true) => {
                self.record_coercion(expr, Coercion::Unsized { source, target });
                self.record_expr(expr, target);
                target
            }
            Ok(false) | Err(()) => self.error_ty(),
        }
    }

    /// Decides and proves a custom-DST coercion without recording it.
    ///
    /// `Ok(false)` means the target is not a pointer to a custom DST.
    fn plan_custom_dst(
        &mut self,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
        span: seal_span::Span,
    ) -> Result<bool, ()> {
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
            return Err(());
        };
        let Some((target_kind, target_pointee)) = self.hir.ty_ctxt().ref_parts(target) else {
            return Ok(false);
        };
        if !self.hir.ty_ctxt().is_custom_dst(target_pointee) {
            return Ok(false);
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
            .help("only a pointer to a sized value can be unsized")
            .emit();
            return Err(());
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
            return Err(());
        };
        if !self.prove_unsize_terminal(span, target_pointee, plan.terminal) {
            return Err(());
        }
        Ok(true)
    }

    /// Proves the trait object of a structural unsizing terminal.
    ///
    /// An `ArrayToSlice` terminal has no obligation. A `ConcreteToDyn` terminal
    /// needs `Concrete: Trait` and an implementation that chooses every bound
    /// associated type. This reports missing, ambiguous, or recursive proofs
    /// and binding mismatches, then returns `false` so the caller can produce
    /// the error type.
    pub(super) fn prove_unsize_terminal(
        &mut self,
        span: seal_span::Span,
        target_pointee: seal_ty::TyId,
        terminal: seal_ty::UnsizeTerminal,
    ) -> bool {
        let seal_ty::UnsizeTerminal::ConcreteToDyn { trait_ref, .. } = terminal else {
            return true;
        };
        let Some(target_object) = self.terminal_trait_object(target_pointee) else {
            self.error(
                codes::E3047,
                span,
                "the unsizing plan does not end at a trait object",
            )
            .help("use a legal trait-object terminal for the pointer pointee")
            .emit();
            return false;
        };
        let checked = self.normalize_and_check(target_object, span);
        if self.is_error(checked) {
            return false;
        }
        let goal = self.principal_object_goal(
            trait_ref.trait_def,
            trait_ref.self_ty,
            trait_ref.args,
            trait_ref.bindings,
        );
        match self.prove_trait(goal) {
            Proof::Proven => self.verify_object_bindings(trait_ref.self_ty, target_object, span),
            Proof::Missing => {
                // A binding mismatch proves the bare goal but not the goal with
                // its associated-type promises. The binding check then names the
                // type the implementation actually chose.
                let bare = TraitRef::new(trait_ref.trait_def, trait_ref.self_ty, trait_ref.args);
                if self
                    .hir
                    .ty_ctxt()
                    .bindings_entries(trait_ref.bindings)
                    .is_empty()
                    || self.prove_trait(bare) != Proof::Proven
                {
                    self.report_missing_trait_object_impl(span, trait_ref.self_ty, target_object);
                    false
                } else {
                    self.verify_object_bindings(trait_ref.self_ty, target_object, span);
                    false
                }
            }
            Proof::Ambiguous => {
                self.report_ambiguous_trait_object_impl(span, trait_ref.self_ty, target_object);
                false
            }
            Proof::Recursive => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "cannot prove a unique implementation of `{}` for `{}`",
                        self.ty_text(target_object),
                        self.ty_text(trait_ref.self_ty)
                    ),
                )
                .help("the proof depends on itself; remove the recursive bound")
                .emit();
                false
            }
        }
    }

    /// Follows a custom DST's trailing fields to the trait object that supplies
    /// its metadata. A direct trait object is returned unchanged.
    fn terminal_trait_object(&self, mut pointee: seal_ty::TyId) -> Option<seal_ty::TyId> {
        loop {
            match self.hir.ty_ctxt().kind(pointee) {
                TyKind::Dyn { .. } => return Some(pointee),
                TyKind::Adt { adt, args, .. } => {
                    pointee = self.hir.ty_ctxt().unsized_tail(adt, args)?.field_ty;
                }
                _ => return None,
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

    /// Attempts an owning-wrapper conversion from `source` to `target`.
    ///
    /// `Ok(false)` means the pair is not two instantiations of one struct, so
    /// the ordinary coercions and mismatch decide it. `Err(())` means the
    /// pair opted in but the structural or lifetime contract rejected it.
    fn coerce_owning_wrapper(
        &mut self,
        expr: HirExprId,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
    ) -> Result<bool, ()> {
        let (source_adt, target_adt) = {
            let tcx = self.hir.ty_ctxt();
            let (Some((source_adt, _)), Some((target_adt, _))) =
                (adt_parts(tcx, source), adt_parts(tcx, target))
            else {
                return Ok(false);
            };
            (source_adt, target_adt)
        };
        if source_adt != target_adt || source == target {
            return Ok(false);
        }
        // A generic expected type can still be the source's type after
        // inference. Unifying here keeps the ordinary compatibility path
        // responsible for that case instead of reporting a missing marker.
        if self.infer.unify(self.hir.ty_ctxt(), source, target).is_ok() {
            return Ok(false);
        }

        let span = self.body().expr(expr).span;
        let goal = seal_ty::TraitRef::new(
            self.hir.coerce_unsized_trait(),
            source,
            self.hir.ty_ctxt().substs(&[target]),
        );
        match self.prove_trait(goal) {
            Proof::Missing => {
                self.error(
                    codes::E3001,
                    span,
                    format!(
                        "mismatched types: expected `{}`, found `{}`",
                        self.ty_text(target),
                        self.ty_text(source)
                    ),
                )
                .help(
                    "implement `CoerceUnsized` for the source wrapper when it owns exactly one pointer field",
                )
                .emit();
                return Err(());
            }
            Proof::Ambiguous => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "more than one `CoerceUnsized` implementation matches `{}` to `{}`",
                        self.ty_text(source),
                        self.ty_text(target)
                    ),
                )
                .help("remove the overlapping implementation, or disambiguate the trait arguments")
                .emit();
                return Err(());
            }
            Proof::Recursive => {
                self.error(
                    codes::E3046,
                    span,
                    format!(
                        "cannot prove a unique `CoerceUnsized` implementation from `{}` to `{}`",
                        self.ty_text(source),
                        self.ty_text(target)
                    ),
                )
                .help("the proof depends on itself; remove the recursive bound")
                .emit();
                return Err(());
            }
            Proof::Proven => {}
        }

        let plan = match self.hir.ty_ctxt().coerce_unsized_plan(source, target) {
            Ok(plan) => plan,
            Err(seal_ty::CoerceUnsizeError::Incompatible) => {
                self.error(
                    codes::E3047,
                    span,
                    format!(
                        "cannot coerce `{}` to `{}` because their owning layouts do not agree",
                        self.ty_text(source),
                        self.ty_text(target)
                    ),
                )
                .help(
                    "the implementation must keep one struct definition, one changed field, identical siblings, and a legal unsizing terminal",
                )
                .emit();
                return Err(());
            }
            Err(seal_ty::CoerceUnsizeError::Cycle) => {
                self.error(
                    codes::E3136,
                    span,
                    format!(
                        "the owning unsizing path from `{}` to `{}` forms a cycle",
                        self.ty_text(source),
                        self.ty_text(target)
                    ),
                )
                .help("break the cycle in the changed field")
                .emit();
                return Err(());
            }
            Err(seal_ty::CoerceUnsizeError::Depth) => {
                self.error(
                    codes::E3136,
                    span,
                    format!(
                        "the owning unsizing path from `{}` to `{}` exceeds {} levels",
                        self.ty_text(source),
                        self.ty_text(target),
                        seal_ty::MAX_COERCE_UNSIZE_DEPTH
                    ),
                )
                .help("use a shallower wrapper around the owning pointer")
                .emit();
                return Err(());
            }
        };

        if self.in_const_context() {
            self.error(
                codes::E3137,
                span,
                "owning unsizing is not allowed in a constant context",
            )
            .help(
                "construct the wrapper at run time; a constant cannot build the converted pointer",
            )
            .emit();
            return Err(());
        }

        let Some(terminal_pointee) =
            self.prove_owning_wrapper_path(span, source, target, &plan.path)
        else {
            self.error(
                codes::E3047,
                span,
                format!(
                    "cannot coerce `{}` to `{}` because the owning plan has no pointer terminal",
                    self.ty_text(source),
                    self.ty_text(target)
                ),
            )
            .help("the changed field must reach a pointer with a legal unsizing terminal")
            .emit();
            return Err(());
        };
        if !self.prove_unsize_terminal(span, terminal_pointee, plan.terminal) {
            return Err(());
        }

        self.record_coercion(expr, Coercion::CoerceUnsized { source, target });
        Ok(true)
    }

    /// Proves every nested wrapper on the changed-field path and returns the
    /// target pointer's pointee.
    fn prove_owning_wrapper_path(
        &mut self,
        span: seal_span::Span,
        source: seal_ty::TyId,
        target: seal_ty::TyId,
        path: &[usize],
    ) -> Option<seal_ty::TyId> {
        let mut current_source = source;
        let mut current_target = target;
        for (position, index) in path.iter().enumerate() {
            if let (Some(_), Some(target_pointee)) = (
                pointer_pointee(self.hir.ty_ctxt(), current_source),
                pointer_pointee(self.hir.ty_ctxt(), current_target),
            ) {
                return Some(target_pointee);
            }
            let (source_adt, source_args) = adt_parts(self.hir.ty_ctxt(), current_source)?;
            let (target_adt, target_args) = adt_parts(self.hir.ty_ctxt(), current_target)?;
            if position > 0 {
                let goal = seal_ty::TraitRef::new(
                    self.hir.coerce_unsized_trait(),
                    current_source,
                    self.hir.ty_ctxt().substs(&[current_target]),
                );
                match self.prove_trait(goal) {
                    Proof::Proven => {}
                    Proof::Missing => {
                        self.error(
                            codes::E3047,
                            span,
                            format!(
                                "the nested wrapper `{}` does not implement `CoerceUnsized` for `{}`",
                                self.ty_text(current_source),
                                self.ty_text(current_target)
                            ),
                        )
                        .help("implement `CoerceUnsized` for the nested owning wrapper too")
                        .emit();
                        return None;
                    }
                    Proof::Ambiguous | Proof::Recursive => {
                        self.error(
                            codes::E3046,
                            span,
                            format!(
                                "cannot prove a unique nested `CoerceUnsized` implementation from `{}` to `{}`",
                                self.ty_text(current_source),
                                self.ty_text(current_target)
                            ),
                        )
                        .help("remove the overlapping or recursive implementation")
                        .emit();
                        return None;
                    }
                }
            }
            if source_adt != target_adt {
                return None;
            }
            let field = self.hir.ty_ctxt().adt(source_adt).fields.get(*index)?.ty;
            current_source = self.hir.ty_ctxt().substitute(field, source_args);
            current_source = self
                .hir
                .ty_ctxt()
                .concrete_definition(current_source)
                .unwrap_or(current_source);
            current_target = self.hir.ty_ctxt().substitute(field, target_args);
            current_target = self
                .hir
                .ty_ctxt()
                .concrete_definition(current_target)
                .unwrap_or(current_target);
        }
        match (
            pointer_pointee(self.hir.ty_ctxt(), current_source),
            pointer_pointee(self.hir.ty_ctxt(), current_target),
        ) {
            (Some(_), Some(target_pointee)) => Some(target_pointee),
            _ => None,
        }
    }
}

/// Returns the aggregate and its arguments when `ty` is an ADT instantiation.
fn adt_parts(
    tcx: &seal_ty::TyCtxt,
    ty: seal_ty::TyId,
) -> Option<(seal_ty::AdtId, seal_ty::SubstsId)> {
    match tcx.kind(ty) {
        TyKind::Adt { adt, args, .. } => Some((adt, args)),
        _ => None,
    }
}

/// Returns a pointer's pointee, regardless of its reference family.
fn pointer_pointee(tcx: &seal_ty::TyCtxt, ty: seal_ty::TyId) -> Option<seal_ty::TyId> {
    match tcx.kind(ty) {
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => Some(pointee),
        _ => None,
    }
}

/// The family and mutability of one pointer type.
///
/// A coercion preserves both: a raw pointer never becomes a checked reference,
/// and shared never becomes exclusive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerFamily {
    /// A checked reference, `*T` or `*mut T`.
    Reference(RefKind),
    /// A raw pointer, `*raw T` or `*raw mut T`.
    Raw(RawPtrKind),
}

/// Returns the family, mutability, and pointee of a pointer type.
fn pointer_family(
    tcx: &seal_ty::TyCtxt,
    ty: seal_ty::TyId,
) -> Option<(PointerFamily, seal_ty::TyId)> {
    match tcx.kind(ty) {
        TyKind::Ref { kind, pointee, .. } => Some((PointerFamily::Reference(kind), pointee)),
        TyKind::RawPtr { kind, pointee } => Some((PointerFamily::Raw(kind), pointee)),
        _ => None,
    }
}
