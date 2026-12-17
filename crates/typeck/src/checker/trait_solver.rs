//! Trait-bound proof search.
//!
//! The solver works on the semantic types recorded by HIR: a goal is a
//! [`TraitRef`], and candidates are the trait implementations declared in the
//! current file. Matching is structural and deliberately non-inferential: by
//! the time a bound is checked, every inference variable has been resolved, so
//! an unresolved type is a user error (`E3038`), not a solver decision.
//!
//! Proofs are cached per body and keyed by the resolved goal. Recursion is
//! bounded and guarded by an active-goal stack, so a conditional impl that
//! depends on itself yields `E3042` instead of overflowing the stack.

use seal_def::DefId;
use seal_hash::{FxHashMap, FxHashSet};
use seal_hir::Hir;
use seal_ty::{
    Bound, ConstArg, ConstParamId, GenericArg, GenericParamDef, GenericParamKind, ParamEnv,
    ParamTyId, TraitRef, TyId, TyKind,
};

use super::projection;

/// The maximum number of nested proof steps for one goal.
pub(super) const MAX_PROOF_DEPTH: usize = 32;

/// The result of proving one trait goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Proof {
    /// Exactly one implementation satisfies the goal.
    Proven,
    /// No implementation and no bound satisfies the goal.
    Missing,
    /// More than one implementation satisfies the goal.
    Ambiguous,
    /// The proof depends on itself or exceeded the depth limit.
    Recursive,
}

/// Shared state for one top-level proof.
pub(super) struct Solver<'a> {
    pub(super) hir: &'a Hir,
    pub(super) env: &'a ParamEnv,
    pub(super) evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
    pub(super) cache: &'a mut FxHashMap<TraitRef, Proof>,
    pub(super) active: FxHashSet<TraitRef>,
}

impl<'a> Solver<'a> {
    /// Creates a solver over `hir` and the caller's parameter environment.
    pub(super) fn new(
        hir: &'a Hir,
        env: &'a ParamEnv,
        evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
        cache: &'a mut FxHashMap<TraitRef, Proof>,
    ) -> Self {
        Self {
            hir,
            env,
            evaluator,
            cache,
            active: FxHashSet::default(),
        }
    }

    /// Proves `goal`, using and updating the cache.
    pub(super) fn prove(&mut self, goal: TraitRef, depth: usize) -> Proof {
        if let Some(proof) = self.cache.get(&goal) {
            return *proof;
        }
        if depth >= MAX_PROOF_DEPTH || !self.active.insert(goal) {
            return Proof::Recursive;
        }
        let proof = self.search(goal, depth);
        self.active.remove(&goal);
        self.cache.insert(goal, proof);
        proof
    }

    fn search(&mut self, goal: TraitRef, depth: usize) -> Proof {
        match self.hir.ty_ctxt().kind(goal.self_ty) {
            TyKind::Error => Proof::Proven,
            TyKind::Param(param) => self.prove_from_env(goal, param),
            TyKind::Projection { .. } => self.prove_from_projection(goal),
            TyKind::Dyn { .. } => self.prove_from_dyn(goal),
            _ => self.prove_from_impls(goal, depth),
        }
    }

    /// Proves a goal for a rigid parameter from its visible bounds.
    fn prove_from_env(&mut self, goal: TraitRef, param: ParamTyId) -> Proof {
        let mut found = Vec::new();
        for bound in self.env.bounds(param) {
            let Bound::Trait(candidate) = bound else {
                continue;
            };
            self.collect_supertrait_goals(candidate, goal, &mut found);
        }
        // A bound in the environment is itself a proof obligation already assumed
        // for this body, and so is every supertrait it guarantees. Several bounds
        // may reach the same goal (`T: Left + Right` where both extend `Base`):
        // that is one proof, not an ambiguity, because the goal is one trait
        // reference and every path delivers exactly that reference.
        if found.is_empty() {
            Proof::Missing
        } else {
            Proof::Proven
        }
    }

    /// Proves a goal from the bounds an associated type promises.
    ///
    /// `<S as BuildHasher>::Hasher` has no implementation of its own: the
    /// evidence is the declaration's bound (`type Hasher: Hasher`), instantiated
    /// for this projection. Supertraits of each bound count too, exactly as they
    /// do for a type parameter.
    fn prove_from_projection(&mut self, goal: TraitRef) -> Proof {
        let mut found = Vec::new();
        for bound in projection::projection_bounds(self.hir, goal.self_ty) {
            let Bound::Trait(candidate) = bound else {
                continue;
            };
            self.collect_supertrait_goals(&candidate, goal, &mut found);
        }
        if found.is_empty() {
            Proof::Missing
        } else {
            Proof::Proven
        }
    }

    /// Adds the trait reference that matches `goal`, found through `candidate`.
    ///
    /// A goal with bindings is proven only by a reference with the same bindings:
    /// a bare `T: Trait` is not evidence that `T: Trait<A = u8>`. The equality
    /// used here includes the bindings, so a missing one is never silently
    /// accepted. The match is recorded by its own reference, so a diamond of
    /// supertraits contributes one entry instead of one per path.
    fn collect_supertrait_goals(
        &mut self,
        candidate: &TraitRef,
        goal: TraitRef,
        found: &mut Vec<TraitRef>,
    ) {
        if candidate.trait_def == goal.trait_def && self.trait_refs_equal(*candidate, goal) {
            if !found.contains(candidate) {
                found.push(*candidate);
            }
            return;
        }
        let Some(definition) = self.hir.trait_definition(candidate.trait_def) else {
            return;
        };
        for supertrait in &definition.supertraits {
            let Some(instantiated) = self
                .hir
                .ty_ctxt()
                .instantiate_supertrait(*supertrait, *candidate)
            else {
                continue;
            };
            if instantiated.trait_def == goal.trait_def && self.trait_refs_equal(instantiated, goal)
            {
                if !found.contains(&instantiated) {
                    found.push(instantiated);
                }
                return;
            }
            self.collect_supertrait_goals(&instantiated, goal, found);
        }
    }

    /// Proves a goal from the principal trait and supertraits of a trait object.
    ///
    /// [`TyCtxt::dyn_trait_refs`](seal_ty::TyCtxt::dyn_trait_refs) already
    /// flattens supertraits depth-first and removes duplicate paths, so a
    /// diamond does not turn one proof into an ambiguity. Distinct arguments of
    /// the same supertrait remain distinct references and only the exact goal
    /// matches.
    fn prove_from_dyn(&self, goal: TraitRef) -> Proof {
        let refs = self.hir.ty_ctxt().dyn_trait_refs(goal.self_ty);
        if refs.iter().any(|candidate| {
            candidate.trait_def == goal.trait_def && self.trait_refs_equal(*candidate, goal)
        }) {
            Proof::Proven
        } else {
            Proof::Missing
        }
    }

    fn trait_refs_equal(&self, left: TraitRef, right: TraitRef) -> bool {
        left.self_ty == right.self_ty && left.args == right.args && self.bindings_match(left, right)
    }

    /// Returns `true` when `candidate` provides every binding `goal` requires.
    ///
    /// A binding the candidate omits is not evidence: the goal asked for a
    /// specific associated type, and only an equal binding proves it. The
    /// candidate may bind more names than the goal, which is what a bound written
    /// as `T: Trait<A = u8, B = i32>` providing `T: Trait<A = u8>` means.
    fn bindings_match(&self, candidate: TraitRef, goal: TraitRef) -> bool {
        let tcx = self.hir.ty_ctxt();
        tcx.bindings_entries(goal.bindings)
            .into_iter()
            .all(|(assoc, expected)| {
                tcx.binding_of(candidate.bindings, assoc)
                    .is_some_and(|found| found == expected)
            })
    }

    /// Searches declared impls, checking their conditional bounds.
    fn prove_from_impls(&mut self, goal: TraitRef, depth: usize) -> Proof {
        let mut proven = 0usize;
        let mut ambiguous = false;
        for implementation in self
            .hir
            .ty_ctxt()
            .trait_impls_for(goal.trait_def, goal.self_ty)
        {
            let Some((mapping, const_mapping)) = self.match_impl(&implementation.trait_ref, goal)
            else {
                continue;
            };
            let Some(mapping) = self.implementation_provides_bindings(
                &implementation,
                goal,
                &mapping,
                &const_mapping,
            ) else {
                continue;
            };
            match self.check_impl_bounds(implementation.def, &mapping, &const_mapping, depth) {
                Proof::Proven => proven += 1,
                Proof::Recursive => return Proof::Recursive,
                Proof::Ambiguous => ambiguous = true,
                Proof::Missing => {}
            }
        }
        if ambiguous || proven > 1 {
            Proof::Ambiguous
        } else if proven == 1 {
            Proof::Proven
        } else {
            Proof::Missing
        }
    }

    /// Matches an impl header against a goal, returning its parameter mapping.
    fn match_impl(
        &self,
        header: &TraitRef,
        goal: TraitRef,
    ) -> Option<(
        FxHashMap<ParamTyId, TyId>,
        FxHashMap<ConstParamId, ConstArg>,
    )> {
        let mut mapping = FxHashMap::default();
        let mut const_mapping = FxHashMap::default();
        let tcx = self.hir.ty_ctxt();
        if !seal_ty::match_template_with_consts(
            tcx,
            header.self_ty,
            goal.self_ty,
            &mut mapping,
            &mut const_mapping,
        ) {
            return None;
        }
        let header_args = tcx.substs_args(header.args);
        let goal_args = tcx.substs_args(goal.args);
        if header_args.len() != goal_args.len() {
            return None;
        }
        for (pattern, actual) in header_args.into_iter().zip(goal_args) {
            match (pattern, actual) {
                (GenericArg::Type(pattern), GenericArg::Type(actual)) => {
                    if !seal_ty::match_template_with_consts(
                        tcx,
                        pattern,
                        actual,
                        &mut mapping,
                        &mut const_mapping,
                    ) {
                        return None;
                    }
                }
                (GenericArg::Const(pattern), GenericArg::Const(actual)) => {
                    if !seal_ty::match_const_arg(pattern, actual, &mut const_mapping) {
                        return None;
                    }
                }
                (GenericArg::Type(_), GenericArg::Const(_))
                | (GenericArg::Const(_), GenericArg::Type(_)) => return None,
            }
        }
        Some((mapping, const_mapping))
    }

    /// Returns the implementation's mapping when it chooses the goal's bindings.
    ///
    /// An impl header never carries bindings; what it provides is the associated
    /// type map, which names a definition in the impl's own generic scope. The
    /// definition is instantiated with the mapping the header match discovered and
    /// matched with the goal's binding, so `T: Trait<A = u8>` is proven only for
    /// the implementation that actually chooses `u8`.
    ///
    /// Matching a definition may constrain a parameter the header did not mention,
    /// as in `impl<T> Iterator for Cursor { type Item = T; }`. The returned mapping
    /// includes those constraints so the implementation's own bounds are checked
    /// with the same instantiation.
    fn implementation_provides_bindings(
        &self,
        implementation: &seal_ty::TraitImplDef,
        goal: TraitRef,
        mapping: &FxHashMap<ParamTyId, TyId>,
        const_mapping: &FxHashMap<ConstParamId, ConstArg>,
    ) -> Option<FxHashMap<ParamTyId, TyId>> {
        let tcx = self.hir.ty_ctxt();
        let mut mapping = mapping.clone();
        for (assoc, expected) in tcx.bindings_entries(goal.bindings) {
            let definition = implementation.assoc_ty(assoc)?;
            let params = self.hir.flattened_generics(implementation.def);
            let arguments: Vec<GenericArg> = params
                .iter()
                .map(|parameter| match parameter.kind {
                    GenericParamKind::Type(param) => GenericArg::Type(
                        mapping
                            .get(&param)
                            .copied()
                            .unwrap_or_else(|| tcx.param_ty(param)),
                    ),
                    GenericParamKind::Const { param, .. } => GenericArg::Const(
                        const_mapping
                            .get(&param)
                            .copied()
                            .unwrap_or(ConstArg::Param(param)),
                    ),
                })
                .collect();
            let substituted = tcx.substitute(definition, tcx.generic_substs(&arguments));
            let normalized = tcx
                .normalize_with_const(substituted, self.env, self.evaluator)
                .ty;
            let expected = tcx
                .normalize_with_const(expected, self.env, self.evaluator)
                .ty;
            // The definition and the goal may name independent generic
            // parameters. A generic implementation provides every item type its
            // parameter can take, so the definition is a template for the goal;
            // only a concrete mismatch rejects it.
            if !match_type(self.hir, normalized, expected, &mut mapping) {
                return None;
            }
        }
        Some(mapping)
    }

    fn check_impl_bounds(
        &mut self,
        impl_def: DefId,
        mapping: &FxHashMap<ParamTyId, TyId>,
        const_mapping: &FxHashMap<ConstParamId, ConstArg>,
        depth: usize,
    ) -> Proof {
        let params = self.hir.flattened_generics(impl_def);
        let mut arguments = Vec::with_capacity(params.len());
        for parameter in &params {
            match parameter.kind {
                GenericParamKind::Type(param) => {
                    let Some(argument) = mapping.get(&param).copied() else {
                        return Proof::Missing;
                    };
                    arguments.push(GenericArg::Type(argument));
                }
                GenericParamKind::Const { param, .. } => {
                    let Some(argument) = const_mapping.get(&param).copied() else {
                        return Proof::Missing;
                    };
                    arguments.push(GenericArg::Const(argument));
                }
            }
        }
        let substs = self.hir.ty_ctxt().generic_substs(&arguments);
        let mut result = Proof::Proven;
        for parameter in &params {
            let GenericParamKind::Type(param) = parameter.kind else {
                continue;
            };
            let Some(argument) = mapping.get(&param).copied() else {
                return Proof::Missing;
            };
            match self.check_bounds(parameter, argument, substs, depth) {
                Proof::Proven => {}
                Proof::Recursive => return Proof::Recursive,
                Proof::Ambiguous => result = Proof::Ambiguous,
                Proof::Missing => return Proof::Missing,
            }
        }
        result
    }

    fn check_bounds(
        &mut self,
        parameter: &GenericParamDef,
        argument: TyId,
        substs: seal_ty::SubstsId,
        depth: usize,
    ) -> Proof {
        let mut result = Proof::Proven;
        for bound in &parameter.bounds {
            match bound {
                Bound::Sized { relaxed: false } => {
                    if !self.hir.ty_ctxt().is_sized(argument) {
                        return Proof::Missing;
                    }
                }
                Bound::Sized { relaxed: true } => {}
                Bound::Copy => {
                    if !self.hir.ty_ctxt().is_copy_with(argument, self.env) {
                        return Proof::Missing;
                    }
                }
                Bound::Trait(trait_ref) => {
                    let self_ty = self.hir.ty_ctxt().substitute(trait_ref.self_ty, substs);
                    let args: Vec<GenericArg> = self
                        .hir
                        .ty_ctxt()
                        .substs_args(trait_ref.args)
                        .into_iter()
                        .map(|argument| self.hir.ty_ctxt().substitute_generic_arg(argument, substs))
                        .collect();
                    let goal = TraitRef::new(
                        trait_ref.trait_def,
                        self_ty,
                        self.hir.ty_ctxt().generic_substs(&args),
                    );
                    match self.prove(goal, depth + 1) {
                        Proof::Proven => {}
                        Proof::Recursive => return Proof::Recursive,
                        Proof::Ambiguous => result = Proof::Ambiguous,
                        Proof::Missing => return Proof::Missing,
                    }
                }
            }
        }
        result
    }
}

/// Matches a type template against a concrete type, binding template params.
///
/// The algorithm is shared with HIR impl selection and coherence, so the
/// definition lives in [`seal_ty::match_template`].
pub(super) fn match_type(
    hir: &Hir,
    pattern: TyId,
    actual: TyId,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
) -> bool {
    seal_ty::match_template(hir.ty_ctxt(), pattern, actual, mapping)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::{DiagCtxt, SilentEmitter};
    use seal_hir::Hir;
    use seal_span::{FileName, SourceMap};
    use seal_symbol::Interner;
    use seal_ty::{IntTy, ParamEnv, TraitRef, TyId};

    use super::{Proof, Solver};

    fn lower(source: &str) -> (Hir, Interner) {
        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("test source registers");
        let file = map.file(id).expect("registered file exists");
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&map));
        let interner = Interner::new();
        let lexed = seal_lexer::lex(&file, &dcx, &interner);
        let ast = seal_parser::parse(&lexed, &dcx, &interner);
        let hir = Hir::lower(&ast, &dcx, &interner);
        (hir, interner)
    }

    fn object(hir: &Hir, interner: &Interner, name: &str, args: &[TyId]) -> TyId {
        let trait_def = hir
            .trait_def(interner.intern(name))
            .unwrap_or_else(|| panic!("trait `{name}` was not lowered"));
        hir.ty_ctxt().dyn_ty(trait_def, hir.ty_ctxt().substs(args))
    }

    fn goal(hir: &Hir, interner: &Interner, name: &str, object: TyId, args: &[TyId]) -> TraitRef {
        let trait_def = hir
            .trait_def(interner.intern(name))
            .unwrap_or_else(|| panic!("trait `{name}` was not lowered"));
        TraitRef::new(trait_def, object, hir.ty_ctxt().substs(args))
    }

    fn prove(hir: &Hir, goal: TraitRef) -> Proof {
        let env = ParamEnv::new();
        let mut cache = seal_hash::FxHashMap::default();
        Solver::new(hir, &env, None, &mut cache).prove(goal, 0)
    }

    #[test]
    fn dyn_object_proves_principal_and_super_traits() {
        let (hir, interner) = lower("trait Base {} trait Child: Base {} trait Missing {}");
        let object = object(&hir, &interner, "Child", &[]);

        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Child", object, &[])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Base", object, &[])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Missing", object, &[])),
            Proof::Missing
        );
    }

    #[test]
    fn dyn_diamond_supertraits_are_not_ambiguous() {
        let (hir, interner) = lower(
            "trait Root {} trait Left: Root {} trait Right: Root {} trait Leaf: Left + Right {}",
        );
        let object = object(&hir, &interner, "Leaf", &[]);
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Root", object, &[])),
            Proof::Proven
        );
    }

    #[test]
    fn dyn_goals_keep_distinct_trait_arguments() {
        let (hir, interner) =
            lower("trait Convert<T> {} trait Both: Convert<i32> + Convert<bool> {}");
        let object = object(&hir, &interner, "Both", &[]);
        let tcx = hir.ty_ctxt();
        let int = tcx.int_ty(IntTy::I32);
        let bool_ty = tcx.bool_ty();
        let byte = tcx.uint_ty(seal_ty::UintTy::U8);

        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[int])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[bool_ty])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[byte])),
            Proof::Missing
        );
    }
}
