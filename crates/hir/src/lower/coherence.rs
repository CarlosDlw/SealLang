//! Coherence: two impls may not describe the same instance of a trait.
//!
//! The check runs on the impl headers, before any body or method is validated.
//! Two headers overlap when a substitution exists that makes their self types
//! and trait arguments equal and the bounds of both implementations can hold
//! for that substitution. A bound that is already disproved for the unified
//! headers makes the implementations disjoint. An open bound is disproved only
//! when no instantiation of its parameters can satisfy it; ambiguity stays
//! conservative and is rejected here so the solver never has to guess.

use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_ty::{
    Bound, ConstArg, GenericArg, GenericParamKind, ParamEnv, TemplateMatch, TemplateUnifier,
    TraitRef, TyCtxt, TyId, TyKind,
};

use super::Lowering;
use crate::trait_solver::{Proof, Solver};

/// One impl header considered by the coherence check.
struct Header {
    /// The implementation definition, used to identify new headers.
    def: DefId,
    trait_ref: TraitRef,
    self_ty: TyId,
    span: Span,
}

impl Lowering<'_> {
    /// Rejects pairs of trait impls whose headers unify.
    pub(super) fn validate_coherence(&mut self) {
        let pending: FxHashSet<DefId> = self
            .pending_trait_impls
            .iter()
            .map(|implementation| implementation.impl_def)
            .collect();
        let headers: Vec<Header> = self
            .hir
            .trait_impls()
            .into_iter()
            .map(|implementation| Header {
                def: implementation.def,
                span: self.hir.definitions().get(implementation.def).span,
                trait_ref: implementation.trait_ref,
                self_ty: implementation.trait_ref.self_ty,
            })
            .collect();
        for right_index in 1..headers.len() {
            for left_index in 0..right_index {
                let left = &headers[left_index];
                let right = &headers[right_index];
                // A source pair was checked in the header phase; a deferred
                // pass only checks pairs that involve a generated impl.
                if !pending.contains(&left.def) && !pending.contains(&right.def) {
                    continue;
                }
                if left.trait_ref.trait_def != right.trait_ref.trait_def {
                    continue;
                }
                let Some(witness) = self.overlapping_header(left, right) else {
                    continue;
                };
                // Identical concrete nominal impls are the `E2021` family and
                // were already reported while their blocks were collected.
                if self.is_concrete_duplicate(left) && self.is_concrete_duplicate(right) {
                    continue;
                }
                self.report_overlap(left, right, witness);
            }
        }
    }

    /// Rejects a second `Try` implementation for one self type.
    ///
    /// `?` must ask a carrier for exactly one propagation behavior, so a type
    /// cannot expose two `Try` outputs or residuals. The headers are compared by
    /// their self types, not by their trait arguments: two implementations of
    /// `Try` with different outputs are still two behaviors for one carrier.
    ///
    /// A pair whose complete headers overlap was already reported as `E2058`
    /// by [`Lowering::validate_coherence`], so that pair is skipped here to
    /// avoid a second coherence diagnostic. Identical concrete duplicates were
    /// reported as `E2021` while their blocks were collected; they still receive
    /// `E2117`, because one propagation behavior per self type is the stronger
    /// rule.
    pub(super) fn validate_try_impls(&mut self) {
        let try_trait = self.hir.try_trait();
        let pending: FxHashSet<DefId> = self
            .pending_trait_impls
            .iter()
            .map(|implementation| implementation.impl_def)
            .collect();
        let headers: Vec<Header> = self
            .hir
            .trait_impls()
            .into_iter()
            .filter(|implementation| implementation.trait_ref.trait_def == try_trait)
            .map(|implementation| Header {
                def: implementation.def,
                span: self.hir.definitions().get(implementation.def).span,
                trait_ref: implementation.trait_ref,
                self_ty: implementation.trait_ref.self_ty,
            })
            .collect();
        for (right_index, right) in headers.iter().enumerate().skip(1) {
            let Some(left_index) = (0..right_index).find(|left_index| {
                let left = &headers[*left_index];
                (pending.contains(&left.def) || pending.contains(&right.def))
                    && self.self_types_unify(left, right)
                    && !self.reported_as_e2058(left, right)
            }) else {
                continue;
            };
            let left = &headers[left_index];
            let ty = self.display_ty(right.self_ty);
            self.error(
                codes::E2117,
                right.span,
                format!(
                    "`{ty}` has more than one `Try` implementation; a carrier has exactly one propagation behavior"
                ),
            )
            .secondary(left.span, "the first `Try` implementation")
            .help("remove one implementation, or give the carrier a distinct wrapper type")
            .emit();
        }
    }

    /// Returns whether the two self types can describe the same carrier.
    fn self_types_unify(&self, left: &Header, right: &Header) -> bool {
        TemplateUnifier::new(self.hir.ty_ctxt()).unify(left.self_ty, right.self_ty)
    }

    /// Returns whether the overlap pass already reported this pair as `E2058`.
    ///
    /// Identical concrete headers are reported as `E2021` while their blocks
    /// are collected, not by the overlap pass, so the `Try` rule still reports
    /// its own diagnostic for them.
    fn reported_as_e2058(&self, left: &Header, right: &Header) -> bool {
        if left.trait_ref.trait_def != right.trait_ref.trait_def {
            return false;
        }
        if self.overlapping_header(left, right).is_none() {
            return false;
        }
        !(self.is_concrete_duplicate(left) && self.is_concrete_duplicate(right))
    }

    /// Returns the unifying substitution when the two headers can be equal.
    ///
    /// The returned text is empty when the headers are already identical. A
    /// unification whose constraints make one implementation's bounds
    /// impossible is not an overlap: that implementation cannot apply to any
    /// type the other one covers.
    fn overlapping_header(&self, left: &Header, right: &Header) -> Option<Option<String>> {
        let ctxt = self.hir.ty_ctxt();
        let mut unifier = TemplateUnifier::new(ctxt);
        if !unifier.unify(left.trait_ref.self_ty, right.trait_ref.self_ty) {
            return None;
        }
        let left_args = ctxt.substs_args(left.trait_ref.args);
        let right_args = ctxt.substs_args(right.trait_ref.args);
        if left_args.len() != right_args.len() {
            return None;
        }
        for (left_arg, right_arg) in left_args.into_iter().zip(right_args) {
            if !unifier.unify_generic_args(left_arg, right_arg) {
                return None;
            }
        }
        let matched = unifier.into_match();
        if !self.impl_bounds_can_hold(left, &matched, true)
            || !self.impl_bounds_can_hold(right, &matched, false)
        {
            return None;
        }
        let mut bindings: Vec<(String, String)> = matched
            .left()
            .iter()
            .map(|(param, ty)| {
                let name = self.interner.resolve(ctxt.param_data(*param).name);
                (name.to_owned(), self.display_ty(*ty))
            })
            .collect();
        if bindings.is_empty() {
            return Some(None);
        }
        bindings.sort();
        let text = bindings
            .into_iter()
            .map(|(name, ty)| format!("`{name}` = `{ty}`"))
            .collect::<Vec<_>>()
            .join(", ");
        Some(Some(text))
    }

    /// Returns whether every bound declared by one implementation can hold
    /// under a header unification.
    ///
    /// A closed bound is proved with the same solver used for callers. A bound
    /// that still mentions a parameter is checked for a possible instance:
    /// coherence rejects the pair only when no instantiation of the open
    /// parameters can satisfy the bound.
    fn impl_bounds_can_hold(
        &self,
        header: &Header,
        matched: &TemplateMatch,
        use_left: bool,
    ) -> bool {
        let ctxt = self.hir.ty_ctxt();
        let params = self.hir.flattened_generics(header.def);
        let type_mapping = if use_left {
            matched.left()
        } else {
            matched.right()
        };
        let const_mapping = if use_left {
            matched.left_consts()
        } else {
            matched.right_consts()
        };
        let arguments: Vec<GenericArg> = params
            .iter()
            .map(|parameter| match parameter.kind {
                GenericParamKind::Type(param) => GenericArg::Type(
                    type_mapping
                        .get(&param)
                        .copied()
                        .unwrap_or_else(|| ctxt.param_ty(param)),
                ),
                GenericParamKind::Const { param, .. } => GenericArg::Const(
                    const_mapping
                        .get(&param)
                        .copied()
                        .unwrap_or(ConstArg::Param(param)),
                ),
            })
            .collect();
        let substs = ctxt.generic_substs(&arguments);
        for parameter in &params {
            for bound in &parameter.bounds {
                let Bound::Trait(trait_ref) = bound else {
                    continue;
                };
                let self_ty = ctxt.substitute(trait_ref.self_ty, substs);
                let args: Vec<GenericArg> = ctxt
                    .substs_args(trait_ref.args)
                    .into_iter()
                    .map(|argument| ctxt.substitute_generic_arg(argument, substs))
                    .collect();
                let goal = TraitRef::new(trait_ref.trait_def, self_ty, ctxt.generic_substs(&args));
                if goal_has_open_parameters(ctxt, self_ty, &args) {
                    let mut active = FxHashSet::default();
                    if !self.goal_can_hold(goal, 0, &mut active) {
                        return false;
                    }
                } else {
                    let env = ParamEnv::new();
                    let mut cache = FxHashMap::default();
                    if Solver::new(self.hir.as_ref(), &env, None, &mut cache).prove(goal, 0)
                        == Proof::Missing
                    {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Returns `true` for a header with no parameters at all.
    ///
    /// Two identical concrete headers are the `E2021` duplicate family and were
    /// already reported when the block was collected.
    fn is_concrete_duplicate(&self, header: &Header) -> bool {
        if self.hir.ty_ctxt().contains_param(header.self_ty) {
            return false;
        }
        self.hir
            .ty_ctxt()
            .substs_args(header.trait_ref.args)
            .into_iter()
            .all(|argument| match argument {
                seal_ty::GenericArg::Type(ty) => !self.hir.ty_ctxt().contains_param(ty),
                seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_)) => false,
                seal_ty::GenericArg::Const(_) => true,
            })
    }

    /// Returns whether some instantiation of the open parameters can satisfy
    /// `goal` under the implementations declared in the program.
    ///
    /// A goal that the solver proves or leaves ambiguous is possible. Only a
    /// definite `Missing` result is refined by unifying the goal against the
    /// headers of every implementation of the trait and checking whether their
    /// own bounds could hold; a goal whose type is a parameter, projection, or
    /// trait object stays conservatively possible because its shape can change
    /// with the instantiation.
    fn goal_can_hold(
        &self,
        goal: TraitRef,
        depth: usize,
        active: &mut FxHashSet<TraitRef>,
    ) -> bool {
        if depth >= 32 || !active.insert(goal) {
            return true;
        }
        let env = ParamEnv::new();
        let mut cache = FxHashMap::default();
        let proof = Solver::new(self.hir.as_ref(), &env, None, &mut cache).prove(goal, 0);
        let possible = proof != Proof::Missing || self.goal_may_match_impl(goal, depth, active);
        active.remove(&goal);
        possible
    }

    /// Returns whether an implementation header can unify with `goal` and its
    /// bounds can hold for some substitution.
    fn goal_may_match_impl(
        &self,
        goal: TraitRef,
        depth: usize,
        active: &mut FxHashSet<TraitRef>,
    ) -> bool {
        let ctxt = self.hir.ty_ctxt();
        if matches!(
            ctxt.kind(goal.self_ty),
            TyKind::Param(_) | TyKind::Projection { .. } | TyKind::Dyn { .. } | TyKind::Error
        ) {
            return true;
        }
        for implementation in ctxt.trait_impls() {
            let header = implementation.trait_ref;
            if header.trait_def != goal.trait_def {
                continue;
            }
            let mut unifier = TemplateUnifier::new(ctxt);
            if !unifier.unify(goal.self_ty, header.self_ty) {
                continue;
            }
            let goal_args = ctxt.substs_args(goal.args);
            let header_args = ctxt.substs_args(header.args);
            if goal_args.len() != header_args.len() {
                continue;
            }
            let mut unified = true;
            for (left, right) in goal_args.into_iter().zip(header_args) {
                if !unifier.unify_generic_args(left, right) {
                    unified = false;
                    break;
                }
            }
            if !unified {
                continue;
            }
            let matched = unifier.into_match();
            let params = self.hir.flattened_generics(implementation.def);
            let arguments: Vec<GenericArg> = params
                .iter()
                .map(|parameter| match parameter.kind {
                    GenericParamKind::Type(param) => GenericArg::Type(
                        matched
                            .right()
                            .get(&param)
                            .copied()
                            .unwrap_or_else(|| ctxt.param_ty(param)),
                    ),
                    GenericParamKind::Const { param, .. } => GenericArg::Const(
                        matched
                            .right_consts()
                            .get(&param)
                            .copied()
                            .unwrap_or(ConstArg::Param(param)),
                    ),
                })
                .collect();
            let substs = ctxt.generic_substs(&arguments);
            let mut bounds_possible = true;
            for parameter in &params {
                for bound in &parameter.bounds {
                    let Bound::Trait(trait_ref) = bound else {
                        continue;
                    };
                    let self_ty = ctxt.substitute(trait_ref.self_ty, substs);
                    let args: Vec<GenericArg> = ctxt
                        .substs_args(trait_ref.args)
                        .into_iter()
                        .map(|argument| ctxt.substitute_generic_arg(argument, substs))
                        .collect();
                    let bound_goal =
                        TraitRef::new(trait_ref.trait_def, self_ty, ctxt.generic_substs(&args));
                    if !self.goal_can_hold(bound_goal, depth + 1, active) {
                        bounds_possible = false;
                        break;
                    }
                }
                if !bounds_possible {
                    break;
                }
            }
            if bounds_possible {
                return true;
            }
        }
        false
    }

    fn report_overlap(&mut self, left: &Header, right: &Header, witness: Option<String>) {
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(right.trait_ref.trait_def))
            .to_owned();
        let right_ty = self.display_ty(right.self_ty);
        let left_ty = self.display_ty(left.self_ty);
        let message = match witness {
            Some(witness) => format!(
                "the implementation of `{trait_name}` for `{right_ty}` overlaps with an \
                 earlier implementation for `{left_ty}` (both apply when {witness})"
            ),
            None => format!(
                "the implementation of `{trait_name}` for `{right_ty}` overlaps with an \
                 earlier implementation for `{left_ty}`"
            ),
        };
        self.error(codes::E2058, right.span, message)
            .secondary(left.span, "the overlapping implementation")
            .help("remove one of the implementations, or make their headers disjoint")
            .emit();
    }
}

/// Reports whether a trait goal still mentions an open parameter.
///
/// An open goal needs the possible-instance check in [`Lowering::goal_can_hold`],
/// because the rigid solver cannot rule out implementations that apply only to
/// some instantiation of the parameter.
fn goal_has_open_parameters(ctxt: &TyCtxt, self_ty: TyId, args: &[GenericArg]) -> bool {
    if ctxt.contains_param(self_ty) {
        return true;
    }
    args.iter().any(|argument| match argument {
        GenericArg::Type(ty) => ctxt.contains_param(*ty),
        GenericArg::Const(ConstArg::Value { ty, .. })
        | GenericArg::Const(ConstArg::Hole { ty }) => ctxt.contains_param(*ty),
        GenericArg::Const(
            ConstArg::Param(_) | ConstArg::Unevaluated { .. } | ConstArg::Infer(_),
        ) => true,
        GenericArg::Const(ConstArg::Error) => false,
    })
}
