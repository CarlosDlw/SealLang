//! Type checking for postfix propagation.
//!
//! A `?` consumes its carrier through `Try::branch`, which returns the built-in
//! `ControlFlow<Residual, Output>`. The failure payload then has to convert
//! into the innermost return type through `FromResidual<Residual>`. Selection is
//! static for concrete impls and symbolic for trait bounds; both calls and the
//! control-flow layout are recorded so later phases never repeat lookup.

use seal_def::{DefId, DefKind};
use seal_error_codes as codes;
use seal_hash::FxHashMap;
use seal_hir::{ControlFlowVariant, HirExprId, Protocol, ProtocolMethod};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{
    ConstArg, GenericArg, GenericParamDef, ParamTyId, TraitMethodDef, TraitRef, TyId, TyKind,
};

use super::Checker;
use super::flow::Flow;
use super::trait_solver::match_type;
use crate::results::{TryCall, TryExpression};

/// The dispatch target of one selected protocol candidate.
enum TryTarget {
    /// A concrete implementation function with the header's inferred arguments.
    Impl {
        function: DefId,
        seed: FxHashMap<ParamTyId, TyId>,
    },
    /// A method reached through a visible trait bound.
    Bound { method: TraitMethodDef },
}

/// One implementation or bound that can satisfy `Try` or `FromResidual`.
struct TryCandidate {
    trait_ref: TraitRef,
    target: TryTarget,
    span: Option<Span>,
}

/// The harness entry context that cannot host a propagation.
///
/// A test or benchmark entry must return `()`, so it has no destination that
/// could accept a residual. The process entry is different: `main` may return a
/// carrier, and propagation there is checked like any other function.
#[derive(Clone, Copy)]
enum TryEntry {
    Test,
    Bench,
}

impl Checker<'_> {
    /// Types `carrier?` and records the selected protocol.
    ///
    /// The operand is always evaluated, even when the destination or the const
    /// context is already invalid, so every expression keeps a type for later
    /// phases and for the structural test invariants.
    pub(super) fn check_try(
        &mut self,
        expr: HirExprId,
        operand: HirExprId,
        question_span: Span,
        flow: &mut Flow,
    ) -> TyId {
        if self.in_const_context() {
            self.infer_expr(operand, None, flow);
            self.report_const_try(question_span);
            return self.error_ty();
        }

        let carrier_ty = self.infer_expr(operand, None, flow);
        if self.is_error(carrier_ty) {
            return self.error_ty();
        }

        let destination = self.resolve_deep(self.ret);
        if self.is_error(destination) {
            return self.error_ty();
        }
        if self.contains_infer(destination) {
            if self.current_closure.is_some() {
                self.report_closure_result(question_span);
            } else {
                self.report_unresolved_try(question_span);
            }
            return self.error_ty();
        }
        if let Some(entry) = self.try_entry() {
            self.report_entry_try(entry, question_span);
            return self.error_ty();
        }
        if self.contains_infer(carrier_ty) {
            self.report_unresolved_try(question_span);
            return self.error_ty();
        }

        let Some(try_candidate) = self.select_try_candidate(carrier_ty, question_span) else {
            return self.error_ty();
        };
        let Some(mut branch) = self.instantiate_try_candidate(&try_candidate, question_span) else {
            return self.error_ty();
        };
        let Some((residual_ty, output_ty)) = self.control_flow_payloads(branch.ret_ty) else {
            self.report_invalid_branch(carrier_ty, question_span);
            return self.error_ty();
        };
        let residual_ty = self.resolve_deep(residual_ty);
        let output_ty = self.resolve_deep(output_ty);
        if self.is_error(residual_ty) || self.is_error(output_ty) {
            return self.error_ty();
        }
        if self.contains_infer(residual_ty) || self.contains_infer(output_ty) {
            self.report_unresolved_try(question_span);
            return self.error_ty();
        }
        branch.symbolic = Some(self.hir.ty_ctxt().try_trait_ref(
            carrier_ty,
            output_ty,
            residual_ty,
        ));

        let Some(from_candidate) =
            self.select_from_residual_candidate(destination, residual_ty, question_span)
        else {
            return self.error_ty();
        };
        let Some(from_residual) = self.instantiate_try_candidate(&from_candidate, question_span)
        else {
            return self.error_ty();
        };

        let Some((break_variant, continue_variant, break_field, continue_field)) =
            self.control_flow_layout()
        else {
            self.report_invalid_branch(carrier_ty, question_span);
            return self.error_ty();
        };

        self.record_try_expression(
            expr,
            TryExpression {
                branch,
                from_residual,
                carrier_ty,
                output_ty,
                residual_ty,
                control_flow_ty: self.hir.ty_ctxt().control_flow_ty(residual_ty, output_ty),
                break_variant,
                continue_variant,
                break_field,
                continue_field,
            },
        );
        output_ty
    }

    /// Selects exactly one `Try` implementation or bound for `carrier_ty`.
    fn select_try_candidate(&mut self, carrier_ty: TyId, span: Span) -> Option<TryCandidate> {
        let trait_def = self.hir.protocol_trait(Protocol::Try);
        let method_name = self.hir.definitions().name(
            self.hir
                .protocol_defs()
                .method(Protocol::Try, ProtocolMethod::Branch),
        );
        let candidates = self.try_candidates(carrier_ty, trait_def, method_name, None);
        self.choose_try_candidate(candidates, carrier_ty, "Try", None, span)
    }

    /// Selects exactly one `FromResidual<Residual>` implementation or bound for
    /// `destination`.
    fn select_from_residual_candidate(
        &mut self,
        destination: TyId,
        residual_ty: TyId,
        span: Span,
    ) -> Option<TryCandidate> {
        let trait_def = self.hir.protocol_trait(Protocol::FromResidual);
        let method_name = self.hir.definitions().name(
            self.hir
                .protocol_defs()
                .method(Protocol::FromResidual, ProtocolMethod::FromResidual),
        );
        let candidates =
            self.try_candidates(destination, trait_def, method_name, Some(residual_ty));
        self.choose_try_candidate(
            candidates,
            destination,
            "FromResidual",
            Some(residual_ty),
            span,
        )
    }

    /// Collects concrete impls for an ordinary type or visible bounds for a
    /// type parameter. A residual filter restricts selection to conversions
    /// that accept exactly that failure payload.
    fn try_candidates(
        &mut self,
        self_ty: TyId,
        trait_def: DefId,
        method_name: Symbol,
        residual: Option<TyId>,
    ) -> Vec<TryCandidate> {
        if let TyKind::Param(param) = self.hir.ty_ctxt().kind(self_ty) {
            return self.bound_try_candidates(self_ty, param, trait_def, method_name, residual);
        }
        self.impl_try_candidates(self_ty, trait_def, method_name, residual)
    }

    fn impl_try_candidates(
        &mut self,
        self_ty: TyId,
        trait_def: DefId,
        method_name: Symbol,
        residual: Option<TyId>,
    ) -> Vec<TryCandidate> {
        let mut candidates = Vec::new();
        for implementation in self.hir.ty_ctxt().trait_impls_for(trait_def, self_ty) {
            if implementation.trait_ref.trait_def != trait_def {
                continue;
            }
            let mut seed = FxHashMap::default();
            if !match_type(
                self.hir,
                implementation.trait_ref.self_ty,
                self_ty,
                &mut seed,
            ) {
                continue;
            }
            if let Some(residual) = residual {
                let Some(GenericArg::Type(argument)) = self
                    .hir
                    .ty_ctxt()
                    .substs_args(implementation.trait_ref.args)
                    .first()
                    .copied()
                else {
                    continue;
                };
                if !match_type(self.hir, argument, residual, &mut seed) {
                    continue;
                }
            }
            let Some(function) = implementation.method(method_name) else {
                continue;
            };
            candidates.push(TryCandidate {
                trait_ref: implementation.trait_ref,
                target: TryTarget::Impl { function, seed },
                span: Some(self.hir.definitions().get(implementation.def).span),
            });
        }
        candidates
    }

    fn bound_try_candidates(
        &mut self,
        self_ty: TyId,
        param: ParamTyId,
        trait_def: DefId,
        method_name: Symbol,
        residual: Option<TyId>,
    ) -> Vec<TryCandidate> {
        let mut candidates = Vec::new();
        for trait_ref in self.visible_traits(param) {
            if trait_ref.trait_def != trait_def || trait_ref.self_ty != self_ty {
                continue;
            }
            if let Some(residual) = residual {
                let args = self.hir.ty_ctxt().type_args(trait_ref.args);
                if args.len() != 1 || args[0] != residual {
                    continue;
                }
            }
            let Some(definition) = self.hir.trait_definition(trait_def) else {
                continue;
            };
            let Some(method) = definition.method(method_name).cloned() else {
                continue;
            };
            candidates.push(TryCandidate {
                trait_ref,
                target: TryTarget::Bound { method },
                span: None,
            });
        }
        candidates
    }

    fn choose_try_candidate(
        &mut self,
        mut candidates: Vec<TryCandidate>,
        selected_ty: TyId,
        trait_name: &str,
        residual: Option<TyId>,
        span: Span,
    ) -> Option<TryCandidate> {
        match candidates.len() {
            0 => {
                if trait_name == "Try" {
                    self.report_missing_try(selected_ty, span);
                } else if let Some(residual) = residual {
                    self.report_missing_from_residual(selected_ty, residual, span);
                } else {
                    self.report_missing_try(selected_ty, span);
                }
                None
            }
            1 => candidates.pop(),
            _ => {
                self.report_ambiguous_try(selected_ty, trait_name, span, &candidates);
                None
            }
        }
    }

    /// Instantiates the selected method and resolves every type argument.
    ///
    /// The generic arguments are resolved before the normal call finishing pass
    /// so an uninferable protocol type is reported as `E3116`, not as a generic
    /// argument error.
    fn instantiate_try_candidate(
        &mut self,
        candidate: &TryCandidate,
        span: Span,
    ) -> Option<TryCall> {
        match &candidate.target {
            TryTarget::Impl { function, seed } => {
                let instantiated = self.instantiate_function(*function, seed, None, None);
                let args =
                    self.finish_try_arguments(&instantiated.generics, &instantiated.args, span)?;
                let substs = self.hir.ty_ctxt().generic_substs(&args);
                let signature = self.signature(*function)?.clone();
                let ret_ty = self.substitute(signature.ret, substs);
                Some(TryCall {
                    instance: Some(*function),
                    symbolic: Some(self.substitute_trait_ref(candidate.trait_ref, substs)),
                    parameters: args,
                    ret_ty,
                })
            }
            TryTarget::Bound { method } => {
                let instantiated =
                    self.instantiate_trait_method(candidate.trait_ref, method, None, None)?;
                let args =
                    self.finish_try_arguments(&instantiated.generics, &instantiated.args, span)?;
                let substs = self.hir.ty_ctxt().generic_substs(&args);
                let ret_ty = self.substitute(method.signature.ret, substs);
                Some(TryCall {
                    instance: None,
                    symbolic: Some(candidate.trait_ref),
                    parameters: args,
                    ret_ty,
                })
            }
        }
    }

    fn finish_try_arguments(
        &mut self,
        generics: &[GenericParamDef],
        args: &[GenericArg],
        span: Span,
    ) -> Option<Vec<GenericArg>> {
        let unresolved = args.iter().any(|argument| match *argument {
            GenericArg::Type(ty) => {
                let ty = self.resolve_deep(ty);
                !self.is_error(ty) && self.contains_infer(ty)
            }
            GenericArg::Const(ConstArg::Infer(_)) => true,
            GenericArg::Const(_) => false,
        });
        if unresolved {
            self.report_unresolved_try(span);
            return None;
        }
        self.finish_arguments(generics, args, span)
    }

    /// Splits `ControlFlow<Residual, Output>` into its break and continue
    /// payloads.
    fn control_flow_payloads(&self, ty: TyId) -> Option<(TyId, TyId)> {
        let TyKind::Adt { adt, args, .. } = self.hir.ty_ctxt().kind(ty) else {
            return None;
        };
        if adt != self.hir.control_flow_adt() {
            return None;
        }
        let args = self.hir.ty_ctxt().type_args(args);
        (args.len() == 2).then(|| (args[0], args[1]))
    }

    /// Returns the variant and field indices of the built-in `ControlFlow`.
    fn control_flow_layout(&self) -> Option<(usize, usize, usize, usize)> {
        let defs = self.hir.control_flow_defs();
        let definition = self.hir.ty_ctxt().adt(self.hir.control_flow_adt());
        let break_variant = definition.variant_index(defs.variant(ControlFlowVariant::Break))?;
        let continue_variant =
            definition.variant_index(defs.variant(ControlFlowVariant::Continue))?;
        let break_field = definition
            .variant(break_variant)?
            .fields
            .iter()
            .position(|field| field.def == defs.field(ControlFlowVariant::Break))?;
        let continue_field = definition
            .variant(continue_variant)?
            .fields
            .iter()
            .position(|field| field.def == defs.field(ControlFlowVariant::Continue))?;
        Some((
            break_variant.as_usize(),
            continue_variant.as_usize(),
            break_field,
            continue_field,
        ))
    }

    /// Returns the harness entry that owns the current body, when it cannot
    /// propagate. A closure inside an entry point is its own destination.
    fn try_entry(&self) -> Option<TryEntry> {
        if self.current_closure.is_some() {
            return None;
        }
        let owner = self.owner?;
        if self.hir.definitions().get(owner).kind != DefKind::Function {
            return None;
        }
        if self.hir.is_test(owner) {
            return Some(TryEntry::Test);
        }
        if self.hir.definitions().is_bench(owner) {
            return Some(TryEntry::Bench);
        }
        None
    }

    /// Returns whether the current body is the process entry point.
    ///
    /// The entry propagates like any other function, so its return type must
    /// convert the residual. When it does not, the help names the entry's own
    /// option instead of a trait implementation the user cannot add to a
    /// scalar.
    fn in_process_entry(&self) -> bool {
        if self.current_closure.is_some() {
            return false;
        }
        let Some(owner) = self.owner else {
            return false;
        };
        let data = self.hir.definitions().get(owner);
        data.kind == DefKind::Function
            && data.parent.is_none()
            && self.interner.resolve(data.name) == "main"
    }

    fn report_const_try(&self, span: Span) {
        self.error(
            codes::E3113,
            span,
            "`?` cannot be used in a constant context",
        )
        .help("propagation is a runtime operation; move the fallible work out of the constant")
        .emit();
    }

    fn report_closure_result(&self, span: Span) {
        self.error(
            codes::E3114,
            span,
            "cannot infer the closure's return type for `?`",
        )
        .help(
            "annotate the closure's return type, or use it where a function pointer or `Fn` signature supplies the result",
        )
        .emit();
    }

    fn report_entry_try(&self, entry: TryEntry, span: Span) {
        let (message, help) = match entry {
            TryEntry::Test => (
                "`?` cannot be used in a `@test` or `test func`",
                "move the fallible work into a helper that returns the carrier, then match or assert the result in the test",
            ),
            TryEntry::Bench => (
                "`?` cannot be used in a `@bench` or `bench func`",
                "move the fallible work into a helper that returns the carrier, then match or assert the result in the benchmark",
            ),
        };
        self.error(codes::E3112, span, message).help(help).emit();
    }

    fn report_missing_try(&self, carrier_ty: TyId, span: Span) {
        self.error(
            codes::E3111,
            span,
            format!(
                "`?` needs a `Try` implementation for `{}`",
                self.ty_text(carrier_ty)
            ),
        )
        .help("implement `Try<Output, Residual>` for the carrier, or add a `Try` bound")
        .emit();
    }

    fn report_invalid_branch(&self, carrier_ty: TyId, span: Span) {
        self.error(
            codes::E3111,
            span,
            format!(
                "`?` needs a `Try` implementation for `{}`",
                self.ty_text(carrier_ty)
            ),
        )
        .help("`Try::branch` must return `ControlFlow<Residual, Output>`")
        .emit();
    }

    fn report_missing_from_residual(&self, destination: TyId, residual: TyId, span: Span) {
        let destination = self.ty_text(destination);
        let residual = self.ty_text(residual);
        let help = if self.in_process_entry() {
            format!(
                "make `main` return a carrier that converts `{residual}`, such as `Result<T, E>`, or convert explicitly with `map_err`/`ok_or`/`ok`"
            )
        } else {
            format!(
                "implement `FromResidual<{residual}>` for `{destination}`, or convert explicitly with `map_err`/`ok_or`/`ok`"
            )
        };
        self.error(
            codes::E3112,
            span,
            format!("`?` cannot convert `{residual}` into `{destination}`"),
        )
        .help(help)
        .emit();
    }

    fn report_unresolved_try(&self, span: Span) {
        self.error(codes::E3116, span, "cannot infer the result of `?`")
            .help("add a type annotation for the carrier, output, residual, or destination")
            .emit();
    }

    fn report_ambiguous_try(
        &self,
        selected_ty: TyId,
        trait_name: &str,
        span: Span,
        candidates: &[TryCandidate],
    ) {
        let listed = candidates
            .iter()
            .map(|candidate| self.try_candidate_text(candidate))
            .collect::<Vec<_>>()
            .join(", ");
        let mut diagnostic = self
            .error(
                codes::E3115,
                span,
                format!(
                    "`?` is ambiguous for `{}`: more than one candidate applies",
                    self.ty_text(selected_ty)
                ),
            )
            .help(format!("the `{trait_name}` candidates are {listed}"));
        for candidate in candidates {
            if let Some(span) = candidate.span {
                diagnostic = diagnostic.secondary(span, "candidate declared here");
            }
        }
        diagnostic.emit();
    }

    fn try_candidate_text(&self, candidate: &TryCandidate) -> String {
        let args = self.hir.ty_ctxt().substs_args(candidate.trait_ref.args);
        let args = args
            .iter()
            .map(|argument| self.display_generic_arg(*argument))
            .collect::<Vec<_>>()
            .join(", ");
        let name = self.hir.definitions().name(candidate.trait_ref.trait_def);
        let name = self.interner.resolve(name);
        format!(
            "`{}<{}> for {}`",
            name,
            args,
            self.ty_text(candidate.trait_ref.self_ty)
        )
    }
}
