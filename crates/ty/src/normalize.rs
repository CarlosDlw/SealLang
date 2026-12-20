//! Normalization of associated-type projections.
//!
//! A projection names the type one implementation chooses. Normalization is the
//! query that answers which type that is: it rewrites a projection to the
//! implementation's definition when the implementation is known, to the binding
//! recorded by a bound or a trait object when that is the evidence, and leaves it
//! rigid when neither exists yet.
//!
//! Normalization never guesses. It is a query over a fixed [`TyCtxt`] and
//! [`ParamEnv`]: it proves no obligation, adds no inference step, and reports no
//! diagnostic. Inference does not call it, so unification stays syntactic and a
//! projection is never "resolved" by binding a variable.
//!
//! Every resolution is bounded. A cycle in the associated-type graph, or a chain
//! deeper than [`MAX_NORMALIZE_DEPTH`], reports [`NormalizeStatus::Ambiguous`]
//! instead of overflowing the stack.

use seal_def::DefId;
use seal_hash::{FxHashMap, FxHashSet};

use crate::const_arg::{ConstArg, ConstEvalOutcome, ConstEvaluator, GenericArg};
use crate::ctxt::TyCtxt;
use crate::generics::{Bound, GenericParamKind, ParamEnv, TraitRef};
use crate::id::{AdtId, BindingsId, ParamTyId, SubstsId, TyId};
use crate::kind::TyKind;
use crate::trait_solver::{Proof, Solver};

/// The deepest chain of projections one normalization follows.
///
/// The limit is generous for real code and small enough that a malformed cycle
/// cannot exhaust the stack. Reaching it reports
/// [`NormalizeStatus::Ambiguous`], never a silent truncation.
pub const MAX_NORMALIZE_DEPTH: usize = 32;

/// How far one normalization got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NormalizeStatus {
    /// Every projection was replaced by a type that has no unresolved
    /// projection of its own.
    Resolved,
    /// The projection has no definition yet, because its self type is a
    /// parameter whose bounds do not bind it.
    ///
    /// A rigid projection is a valid, distinct type. It never equals a concrete
    /// type, and it becomes concrete when the parameter is instantiated.
    Rigid,
    /// More than one candidate applies, or the resolution exceeded the depth
    /// limit or observed a cycle.
    Ambiguous,
    /// No candidate applies: the trait is not implemented for the self type, or
    /// no visible bound declares the trait.
    Missing,
}

impl NormalizeStatus {
    /// Returns the least resolved of two statuses.
    ///
    /// The order is `Resolved`, then `Rigid`, then `Missing`, then `Ambiguous`,
    /// so a composite type is only `Resolved` when every part is.
    fn combine(self, other: Self) -> Self {
        fn rank(status: NormalizeStatus) -> u8 {
            match status {
                NormalizeStatus::Resolved => 0,
                NormalizeStatus::Rigid => 1,
                NormalizeStatus::Missing => 2,
                NormalizeStatus::Ambiguous => 3,
            }
        }
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// The result of normalizing one type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Normalized {
    /// The rewritten type. It equals the input when nothing was resolved.
    pub ty: TyId,
    /// How far the rewrite got.
    pub status: NormalizeStatus,
}

impl Normalized {
    /// Creates a result for a type that is already fully resolved.
    pub fn resolved(ty: TyId) -> Self {
        Self {
            ty,
            status: NormalizeStatus::Resolved,
        }
    }

    /// Returns `true` when the type has no projection left.
    pub fn is_resolved(&self) -> bool {
        self.status == NormalizeStatus::Resolved
    }
}

impl TyCtxt {
    /// Rewrites every projection in `ty` using the implementations and the bounds
    /// visible in `env`.
    ///
    /// The returned status describes the outermost projection, and the worst
    /// status of every child for a composite type: a struct whose field stays
    /// rigid is not fully resolved.
    pub fn normalize(&self, ty: TyId, env: &ParamEnv) -> Normalized {
        Normalizer::new(self, env, None).normalize(ty, 0)
    }

    /// Rewrites every projection and evaluates closed const expressions using
    /// `evaluator`.
    ///
    /// The evaluator is optional only for callers that never request a concrete
    /// value. When it is present, a closed `Unevaluated` argument becomes a
    /// `Value`; a symbolic argument keeps its structural form.
    pub fn normalize_with_const(
        &self,
        ty: TyId,
        env: &ParamEnv,
        evaluator: Option<&dyn ConstEvaluator>,
    ) -> Normalized {
        Normalizer::new(self, env, evaluator).normalize(ty, 0)
    }

    /// Normalizes one const argument under `env`, evaluating a closed
    /// expression through `evaluator`.
    pub fn normalize_const_arg(
        &self,
        argument: ConstArg,
        env: &ParamEnv,
        evaluator: Option<&dyn ConstEvaluator>,
    ) -> ConstArg {
        Normalizer::new(self, env, evaluator).normalize_const(argument, 0)
    }

    /// Rewrites `ty` only when it is itself a projection.
    ///
    /// A composite type is returned unchanged, which lets a caller resolve one
    /// level without walking every argument. A projection is normalized fully, so
    /// the returned status stays honest about what the definition contains.
    pub fn normalize_shallow(&self, ty: TyId, env: &ParamEnv) -> Normalized {
        match self.kind(ty) {
            TyKind::Projection { .. } => Normalizer::new(self, env, None).normalize(ty, 0),
            _ => Normalized::resolved(ty),
        }
    }
}

/// One normalization pass, carrying the bounds and the active projection stack.
struct Normalizer<'a> {
    ctxt: &'a TyCtxt,
    env: &'a ParamEnv,
    evaluator: Option<&'a dyn ConstEvaluator>,
    stack: Vec<(DefId, TyId, SubstsId)>,
    warmed_aggregates: FxHashSet<(AdtId, SubstsId)>,
}

impl<'a> Normalizer<'a> {
    fn new(ctxt: &'a TyCtxt, env: &'a ParamEnv, evaluator: Option<&'a dyn ConstEvaluator>) -> Self {
        Self {
            ctxt,
            env,
            evaluator,
            stack: Vec::new(),
            warmed_aggregates: FxHashSet::default(),
        }
    }

    /// Rewrites `ty`, descending `depth` levels from the outermost type.
    fn normalize(&mut self, ty: TyId, depth: usize) -> Normalized {
        if depth > MAX_NORMALIZE_DEPTH {
            return Normalized {
                ty,
                status: NormalizeStatus::Ambiguous,
            };
        }
        match self.ctxt.kind(ty) {
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => self.resolve(assoc, self_ty, args, depth),
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                let normalized = self.normalize(pointee, depth + 1);
                Normalized {
                    ty: if normalized.ty == pointee {
                        ty
                    } else {
                        self.ctxt.ref_ty_with_region(kind, region, normalized.ty)
                    },
                    status: normalized.status,
                }
            }
            TyKind::RawPtr { kind, pointee } => {
                let normalized = self.normalize(pointee, depth + 1);
                Normalized {
                    ty: if normalized.ty == pointee {
                        ty
                    } else {
                        self.ctxt.raw_ptr_ty_with(kind, normalized.ty)
                    },
                    status: normalized.status,
                }
            }
            TyKind::Array { element, length } => {
                let normalized_element = self.normalize(element, depth + 1);
                let normalized_length = self.normalize_const(length, depth + 1);
                Normalized {
                    ty: if normalized_element.ty == element && normalized_length == length {
                        ty
                    } else {
                        self.ctxt
                            .array_ty_with(normalized_element.ty, normalized_length)
                    },
                    status: normalized_element.status,
                }
            }
            TyKind::Slice { element } => {
                let normalized = self.normalize(element, depth + 1);
                Normalized {
                    ty: if normalized.ty == element {
                        ty
                    } else {
                        self.ctxt.slice_ty(normalized.ty)
                    },
                    status: normalized.status,
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = self.ctxt.tuple_elements(tuple);
                let (resolved, status) = self.normalize_list(elements.clone(), depth + 1);
                Normalized {
                    ty: if resolved == elements {
                        ty
                    } else {
                        self.ctxt.tuple_ty(&resolved)
                    },
                    status,
                }
            }
            TyKind::Adt { adt, args, regions } => {
                let arguments = self.ctxt.substs_args(args);
                let (resolved, status) = self.normalize_generic_list(arguments.clone(), depth + 1);
                let substs = if resolved == arguments {
                    args
                } else {
                    self.ctxt.generic_substs(&resolved)
                };
                if self.evaluator.is_some() && generic_args_closed(self.ctxt, &resolved) {
                    self.warm_aggregate_fields(adt, substs, depth + 1);
                }
                Normalized {
                    ty: if resolved == arguments {
                        ty
                    } else {
                        self.ctxt.adt_ty_with_regions(adt, substs, regions)
                    },
                    status,
                }
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions,
                region,
            } => {
                let arguments = self.ctxt.substs_args(args);
                let (resolved, args_status) =
                    self.normalize_generic_list(arguments.clone(), depth + 1);
                let (resolved_bindings, bindings_status) =
                    self.normalize_bindings(bindings, depth + 1);
                if resolved == arguments && resolved_bindings == bindings {
                    return Normalized {
                        ty,
                        status: args_status.combine(bindings_status),
                    };
                }
                let args = if resolved == arguments {
                    args
                } else {
                    self.ctxt.generic_substs(&resolved)
                };
                Normalized {
                    ty: self.ctxt.dyn_ty_with_regions(
                        trait_def,
                        args,
                        resolved_bindings,
                        regions,
                        region,
                    ),
                    status: args_status.combine(bindings_status),
                }
            }
            TyKind::FnPtr(id) => {
                let definition = self.ctxt.fn_ptr_def(id);
                let (params, mut status) =
                    self.normalize_list(definition.params.clone(), depth + 1);
                let ret = self.normalize(definition.ret, depth + 1);
                status = status.combine(ret.status);
                if params == definition.params && ret.ty == definition.ret {
                    return Normalized { ty, status };
                }
                Normalized {
                    ty: self.ctxt.fn_ptr_ty(crate::FnPtrDef {
                        params,
                        ret: ret.ty,
                        is_unsafe: definition.is_unsafe,
                    }),
                    status,
                }
            }
            TyKind::FnSig(id) => {
                let signature = self.ctxt.fn_sig(id);
                let (params, mut status) = self.normalize_list(signature.params.clone(), depth + 1);
                let ret = self.normalize(signature.ret, depth + 1);
                status = status.combine(ret.status);
                if params == signature.params && ret.ty == signature.ret {
                    return Normalized { ty, status };
                }
                Normalized {
                    ty: self.ctxt.fn_sig_ty(crate::FnSigDef {
                        abi: signature.abi,
                        params,
                        ret: ret.ty,
                        variadic: signature.variadic,
                    }),
                    status,
                }
            }
            _ => Normalized::resolved(ty),
        }
    }

    /// Rewrites the type arguments of a generic argument list.
    fn normalize_generic_list(
        &mut self,
        arguments: Vec<crate::GenericArg>,
        depth: usize,
    ) -> (Vec<crate::GenericArg>, NormalizeStatus) {
        let mut status = NormalizeStatus::Resolved;
        let resolved = arguments
            .into_iter()
            .map(|argument| match argument {
                GenericArg::Type(ty) => {
                    let normalized = self.normalize(ty, depth);
                    status = status.combine(normalized.status);
                    GenericArg::Type(normalized.ty)
                }
                GenericArg::Const(value) => GenericArg::Const(self.normalize_const(value, depth)),
            })
            .collect();
        (resolved, status)
    }

    /// Normalizes one const argument, evaluating it when it is closed.
    fn normalize_const(&mut self, argument: ConstArg, depth: usize) -> ConstArg {
        match argument {
            ConstArg::Unevaluated { def, args } => {
                let arguments = self.ctxt.substs_args(args);
                let (normalized, _) = self.normalize_generic_list(arguments.clone(), depth + 1);
                let args = if normalized == arguments {
                    args
                } else {
                    self.ctxt.generic_substs(&normalized)
                };
                let unresolved = normalized.iter().any(|argument| match argument {
                    GenericArg::Type(ty) => self.ctxt.contains_param(*ty),
                    GenericArg::Const(ConstArg::Value { .. } | ConstArg::Error) => false,
                    GenericArg::Const(_) => true,
                });
                if unresolved {
                    return ConstArg::Unevaluated { def, args };
                }
                if let Some(cached) = self.ctxt.cached_const_eval(def, args) {
                    return cached;
                }
                let Some(evaluator) = self.evaluator else {
                    return ConstArg::Unevaluated { def, args };
                };
                match evaluator.evaluate_const(def, args) {
                    ConstEvalOutcome::Value(value) => {
                        self.ctxt.cache_const_eval(def, args, value);
                        value
                    }
                    ConstEvalOutcome::Symbolic => ConstArg::Unevaluated { def, args },
                    ConstEvalOutcome::Error | ConstEvalOutcome::Internal(_) => {
                        self.ctxt.cache_const_eval(def, args, ConstArg::Error);
                        ConstArg::Error
                    }
                }
            }
            other => other,
        }
    }

    /// Evaluates the closed const expressions in one concrete aggregate's
    /// fields and records the values in the type context.
    ///
    /// The field templates stay generic, but later phases substitute them
    /// without an evaluator. Warming the cache here makes that substitution
    /// return the concrete value instead of an unevaluated expression.
    fn warm_aggregate_fields(&mut self, adt: AdtId, args: SubstsId, depth: usize) {
        if depth > MAX_NORMALIZE_DEPTH || !self.warmed_aggregates.insert((adt, args)) {
            return;
        }
        let field_types: Vec<TyId> = self
            .ctxt
            .adt(adt)
            .all_fields()
            .map(|field| self.ctxt.substitute(field.ty, args))
            .collect();
        for field_ty in field_types {
            if type_has_unevaluated_const(self.ctxt, field_ty) {
                let _ = self.normalize(field_ty, depth + 1);
            }
        }
    }

    /// Rewrites each type of a list, combining the statuses.
    fn normalize_list(&mut self, types: Vec<TyId>, depth: usize) -> (Vec<TyId>, NormalizeStatus) {
        let mut status = NormalizeStatus::Resolved;
        let resolved: Vec<TyId> = types
            .into_iter()
            .map(|ty| {
                let normalized = self.normalize(ty, depth);
                status = status.combine(normalized.status);
                normalized.ty
            })
            .collect();
        (resolved, status)
    }

    /// Rewrites every type one binding list chooses, combining the statuses.
    fn normalize_bindings(
        &mut self,
        bindings: BindingsId,
        depth: usize,
    ) -> (BindingsId, NormalizeStatus) {
        if bindings == BindingsId::EMPTY {
            return (bindings, NormalizeStatus::Resolved);
        }
        let entries = self.ctxt.bindings_entries(bindings);
        let mut status = NormalizeStatus::Resolved;
        let resolved: Vec<(DefId, TyId)> = entries
            .iter()
            .map(|(assoc, ty)| {
                let normalized = self.normalize(*ty, depth);
                status = status.combine(normalized.status);
                (*assoc, normalized.ty)
            })
            .collect();
        if resolved == entries {
            (bindings, status)
        } else {
            (self.ctxt.bindings(&resolved), status)
        }
    }

    /// Resolves one projection, guarding against cycles and depth exhaustion.
    fn resolve(&mut self, assoc: DefId, self_ty: TyId, args: SubstsId, depth: usize) -> Normalized {
        let key = (assoc, self_ty, args);
        if self.stack.contains(&key) {
            return Normalized {
                ty: self.ctxt.projection_ty(assoc, self_ty, args),
                status: NormalizeStatus::Ambiguous,
            };
        }
        self.stack.push(key);
        let normalized = self.resolve_once(assoc, self_ty, args, depth);
        self.stack.pop();
        normalized
    }

    /// Resolves one projection whose cycle key is already on the stack.
    fn resolve_once(
        &mut self,
        assoc: DefId,
        self_ty: TyId,
        args: SubstsId,
        depth: usize,
    ) -> Normalized {
        let self_ty = self.normalize(self_ty, depth + 1);
        let arguments = self.ctxt.substs_args(args);
        let (arguments, args_status) = self.normalize_generic_list(arguments.clone(), depth + 1);
        let args = if self.ctxt.substs_args(args) == arguments {
            args
        } else {
            self.ctxt.generic_substs(&arguments)
        };
        let projection = self.ctxt.projection_ty(assoc, self_ty.ty, args);
        if self_ty.status != NormalizeStatus::Resolved {
            return Normalized {
                ty: projection,
                status: self_ty.status,
            };
        }
        if args_status == NormalizeStatus::Ambiguous {
            return Normalized {
                ty: projection,
                status: args_status,
            };
        }
        let Some(parent) = self.ctxt.assoc_type_trait(assoc) else {
            return Normalized {
                ty: projection,
                status: NormalizeStatus::Missing,
            };
        };
        match self.ctxt.kind(self_ty.ty) {
            TyKind::Param(param) => {
                self.resolve_from_bounds(param, parent, assoc, projection, depth)
            }
            TyKind::Dyn { .. } => {
                self.resolve_from_object(self_ty.ty, parent, assoc, projection, depth)
            }
            TyKind::Infer(_) => Normalized {
                ty: projection,
                status: NormalizeStatus::Rigid,
            },
            _ => self.resolve_from_impls(assoc, parent, self_ty.ty, args, projection, depth),
        }
    }

    /// Resolves a projection rooted at a parameter through its bounds.
    fn resolve_from_bounds(
        &mut self,
        param: ParamTyId,
        parent: DefId,
        assoc: DefId,
        projection: TyId,
        depth: usize,
    ) -> Normalized {
        let candidates: Vec<TraitRef> = self
            .visible_trait_refs(param)
            .into_iter()
            .filter(|trait_ref| trait_ref.trait_def == parent)
            .collect();
        match candidates.as_slice() {
            [] => Normalized {
                ty: projection,
                status: NormalizeStatus::Missing,
            },
            [candidate] => match self.ctxt.binding_of(candidate.bindings, assoc) {
                Some(binding) => self.normalize(binding, depth + 1),
                None => Normalized {
                    ty: projection,
                    status: NormalizeStatus::Rigid,
                },
            },
            _ => Normalized {
                ty: projection,
                status: NormalizeStatus::Ambiguous,
            },
        }
    }

    /// Resolves a projection rooted at a trait object through its bindings.
    fn resolve_from_object(
        &mut self,
        object: TyId,
        parent: DefId,
        assoc: DefId,
        projection: TyId,
        depth: usize,
    ) -> Normalized {
        let candidates: Vec<TraitRef> = self
            .ctxt
            .dyn_trait_refs(object)
            .into_iter()
            .filter(|trait_ref| trait_ref.trait_def == parent)
            .collect();
        match candidates.as_slice() {
            [candidate] => match self.ctxt.binding_of(candidate.bindings, assoc) {
                Some(binding) => self.normalize(binding, depth + 1),
                None => Normalized {
                    ty: projection,
                    status: NormalizeStatus::Missing,
                },
            },
            [] => Normalized {
                ty: projection,
                status: NormalizeStatus::Missing,
            },
            _ => Normalized {
                ty: projection,
                status: NormalizeStatus::Ambiguous,
            },
        }
    }

    /// Resolves a projection by selecting the implementation of its trait.
    fn resolve_from_impls(
        &mut self,
        assoc: DefId,
        parent: DefId,
        self_ty: TyId,
        args: SubstsId,
        projection: TyId,
        depth: usize,
    ) -> Normalized {
        let actual_args = self.ctxt.substs_args(args);
        let mut matched = Vec::new();
        let mut ambiguous_bounds = false;
        let mut cache = FxHashMap::default();
        for implementation in self.ctxt.trait_impls_for(parent, self_ty) {
            let mut mapping = FxHashMap::default();
            let mut const_mapping = FxHashMap::default();
            if !crate::template::match_template_with_consts(
                self.ctxt,
                implementation.trait_ref.self_ty,
                self_ty,
                &mut mapping,
                &mut const_mapping,
            ) {
                continue;
            }
            let pattern_args = self.ctxt.substs_args(implementation.trait_ref.args);
            if pattern_args.len() != actual_args.len()
                || !pattern_args
                    .into_iter()
                    .zip(actual_args.iter().copied())
                    .all(|(pattern, actual)| {
                        crate::template::match_generic_arg_with_consts(
                            self.ctxt,
                            pattern,
                            actual,
                            &mut mapping,
                            &mut const_mapping,
                        )
                    })
            {
                continue;
            }
            let Some(definition) = implementation.assoc_ty(assoc) else {
                continue;
            };
            let complete =
                self.ctxt
                    .flattened_generics(implementation.def)
                    .iter()
                    .all(|parameter| match parameter.kind {
                        GenericParamKind::Type(param) => mapping.contains_key(&param),
                        GenericParamKind::Const { param, .. } => const_mapping.contains_key(&param),
                    });
            if complete {
                let bounds = Solver::new(self.ctxt, self.env, self.evaluator, &mut cache)
                    .check_impl_bounds(implementation.def, &mapping, &const_mapping, depth);
                match bounds {
                    Proof::Proven => {}
                    Proof::Missing => continue,
                    Proof::Ambiguous | Proof::Recursive => {
                        ambiguous_bounds = true;
                        continue;
                    }
                }
            }
            matched.push((implementation, definition, mapping, const_mapping));
        }
        match matched.len() {
            0 if ambiguous_bounds => Normalized {
                ty: projection,
                status: NormalizeStatus::Ambiguous,
            },
            0 => Normalized {
                ty: projection,
                status: NormalizeStatus::Missing,
            },
            1 if !ambiguous_bounds => {
                let Some((implementation, definition, mapping, const_mapping)) = matched.pop()
                else {
                    return Normalized {
                        ty: projection,
                        status: NormalizeStatus::Missing,
                    };
                };
                let definition = self.instantiate_definition(
                    implementation.def,
                    definition,
                    &mapping,
                    &const_mapping,
                );
                self.normalize(definition, depth + 1)
            }
            _ => Normalized {
                ty: projection,
                status: NormalizeStatus::Ambiguous,
            },
        }
    }

    /// Substitutes the arguments discovered while matching into a definition.
    ///
    /// A parameter the match did not reach stands for itself, so a definition
    /// that ignores it keeps a rigid parameter instead of a fabricated type.
    fn instantiate_definition(
        &self,
        impl_def: DefId,
        definition: TyId,
        mapping: &FxHashMap<ParamTyId, TyId>,
        const_mapping: &FxHashMap<crate::ConstParamId, crate::ConstArg>,
    ) -> TyId {
        let params = self.ctxt.flattened_generics(impl_def);
        let arguments: Vec<crate::GenericArg> = params
            .iter()
            .map(|param| match param.kind {
                crate::GenericParamKind::Type(param) => crate::GenericArg::Type(
                    mapping
                        .get(&param)
                        .copied()
                        .unwrap_or_else(|| self.ctxt.param_ty(param)),
                ),
                crate::GenericParamKind::Const { param, .. } => crate::GenericArg::Const(
                    const_mapping
                        .get(&param)
                        .copied()
                        .unwrap_or(crate::ConstArg::Param(param)),
                ),
            })
            .collect();
        let substs = self.ctxt.generic_substs(&arguments);
        self.ctxt.substitute(definition, substs)
    }

    /// Returns every trait reference visible for `param`, including supertraits.
    ///
    /// The list keeps the order the bounds were written in and drops a duplicate
    /// reference, so a diamond of supertraits cannot report the same candidate
    /// twice.
    fn visible_trait_refs(&self, param: ParamTyId) -> Vec<TraitRef> {
        let mut traits = Vec::new();
        let mut seen = FxHashSet::default();
        for bound in self.env.bounds(param) {
            let Bound::Trait(trait_ref) = bound else {
                continue;
            };
            self.collect_trait_refs(*trait_ref, &mut traits, &mut seen);
        }
        traits
    }

    fn collect_trait_refs(
        &self,
        trait_ref: TraitRef,
        traits: &mut Vec<TraitRef>,
        seen: &mut FxHashSet<TraitRef>,
    ) {
        if !seen.insert(trait_ref) {
            return;
        }
        traits.push(trait_ref);
        let Some(definition) = self.ctxt.trait_def(trait_ref.trait_def) else {
            return;
        };
        for supertrait in &definition.supertraits {
            if let Some(instantiated) = self.ctxt.instantiate_supertrait(*supertrait, trait_ref) {
                self.collect_trait_refs(instantiated, traits, seen);
            }
        }
    }
}

/// Returns whether every argument has no parameter, inference variable, or
/// symbolic const expression.
fn generic_args_closed(ctxt: &TyCtxt, arguments: &[GenericArg]) -> bool {
    arguments.iter().all(|argument| match argument {
        GenericArg::Type(ty) => type_closed(ctxt, *ty),
        GenericArg::Const(value) => const_arg_closed(ctxt, *value),
    })
}

/// Returns whether `ty` is fully concrete.
fn type_closed(ctxt: &TyCtxt, ty: TyId) -> bool {
    match ctxt.kind(ty) {
        TyKind::Param(_) | TyKind::Infer(_) => false,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => type_closed(ctxt, pointee),
        TyKind::Array { element, length } => {
            type_closed(ctxt, element) && const_arg_closed(ctxt, length)
        }
        TyKind::Slice { element } => type_closed(ctxt, element),
        TyKind::Tuple(tuple) => ctxt
            .tuple_elements(tuple)
            .into_iter()
            .all(|element| type_closed(ctxt, element)),
        TyKind::Adt { args, .. } => generic_args_closed(ctxt, &ctxt.substs_args(args)),
        TyKind::Dyn { args, bindings, .. } => {
            generic_args_closed(ctxt, &ctxt.substs_args(args))
                && ctxt
                    .bindings_entries(bindings)
                    .into_iter()
                    .all(|(_, ty)| type_closed(ctxt, ty))
        }
        TyKind::Projection { .. } => ctxt
            .concrete_definition(ty)
            .is_some_and(|definition| type_closed(ctxt, definition)),
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            signature
                .params
                .iter()
                .all(|parameter| type_closed(ctxt, *parameter))
                && type_closed(ctxt, signature.ret)
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            definition
                .params
                .iter()
                .all(|parameter| type_closed(ctxt, *parameter))
                && type_closed(ctxt, definition.ret)
        }
        _ => true,
    }
}

fn const_arg_closed(ctxt: &TyCtxt, argument: ConstArg) -> bool {
    match argument {
        ConstArg::Value { ty, .. } => type_closed(ctxt, ty),
        ConstArg::Error => true,
        ConstArg::Param(_)
        | ConstArg::Unevaluated { .. }
        | ConstArg::Hole { .. }
        | ConstArg::Infer(_) => false,
    }
}

/// Returns whether `ty` contains a const argument that still needs evaluation.
fn type_has_unevaluated_const(ctxt: &TyCtxt, ty: TyId) -> bool {
    match ctxt.kind(ty) {
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            type_has_unevaluated_const(ctxt, pointee)
        }
        TyKind::Array { element, length } => {
            matches!(length, ConstArg::Unevaluated { .. })
                || type_has_unevaluated_const(ctxt, element)
        }
        TyKind::Slice { element } => type_has_unevaluated_const(ctxt, element),
        TyKind::Tuple(tuple) => ctxt
            .tuple_elements(tuple)
            .into_iter()
            .any(|element| type_has_unevaluated_const(ctxt, element)),
        TyKind::Adt { args, .. } => ctxt
            .substs_args(args)
            .into_iter()
            .any(|argument| generic_arg_has_unevaluated_const(ctxt, argument)),
        TyKind::Dyn { args, bindings, .. } => {
            ctxt.substs_args(args)
                .into_iter()
                .any(|argument| generic_arg_has_unevaluated_const(ctxt, argument))
                || ctxt
                    .bindings_entries(bindings)
                    .into_iter()
                    .any(|(_, ty)| type_has_unevaluated_const(ctxt, ty))
        }
        TyKind::Projection { self_ty, args, .. } => {
            type_has_unevaluated_const(ctxt, self_ty)
                || ctxt
                    .substs_args(args)
                    .into_iter()
                    .any(|argument| generic_arg_has_unevaluated_const(ctxt, argument))
        }
        TyKind::FnSig(id) => {
            let signature = ctxt.fn_sig(id);
            signature
                .params
                .iter()
                .any(|parameter| type_has_unevaluated_const(ctxt, *parameter))
                || type_has_unevaluated_const(ctxt, signature.ret)
        }
        TyKind::FnPtr(id) => {
            let definition = ctxt.fn_ptr_def(id);
            definition
                .params
                .iter()
                .any(|parameter| type_has_unevaluated_const(ctxt, *parameter))
                || type_has_unevaluated_const(ctxt, definition.ret)
        }
        _ => false,
    }
}

fn generic_arg_has_unevaluated_const(ctxt: &TyCtxt, argument: GenericArg) -> bool {
    match argument {
        GenericArg::Type(ty) => type_has_unevaluated_const(ctxt, ty),
        GenericArg::Const(ConstArg::Unevaluated { .. }) => true,
        GenericArg::Const(_) => false,
    }
}

#[cfg(test)]
mod tests;
