//! Structural matching and unification of type templates.
//!
//! A *template* is a type that may contain declared parameters. Two templates
//! unify when there is a substitution for their parameters that makes them
//! equal. This is different from inference: parameters are rigid inside a body,
//! but two declaration headers are compared by asking whether a common instance
//! exists. Coherence, inherent-impl overlap, and impl selection all need this
//! question, so the algorithm lives next to the type representation instead of
//! in each consumer.

use seal_hash::FxHashMap;

use crate::const_arg::{ConstArg, GenericArg};
use crate::ctxt::TyCtxt;
use crate::id::{BindingsId, ConstParamId, ParamTyId, TyId};
use crate::kind::TyKind;

/// The substitutions that make two templates equal.
///
/// Keys are parameters of the left and right templates respectively. Values are
/// resolved neither deeply nor eagerly: a binding may mention a parameter of the
/// other side, which keeps the algorithm linear.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TemplateMatch {
    left: FxHashMap<ParamTyId, TyId>,
    right: FxHashMap<ParamTyId, TyId>,
    left_consts: FxHashMap<ConstParamId, ConstArg>,
    right_consts: FxHashMap<ConstParamId, ConstArg>,
}

impl TemplateMatch {
    /// Returns the substitution discovered for the left template's type
    /// parameters.
    pub fn left(&self) -> &FxHashMap<ParamTyId, TyId> {
        &self.left
    }

    /// Returns the substitution discovered for the right template's type
    /// parameters.
    pub fn right(&self) -> &FxHashMap<ParamTyId, TyId> {
        &self.right
    }

    /// Returns the substitution discovered for the left template's const
    /// parameters.
    pub fn left_consts(&self) -> &FxHashMap<ConstParamId, ConstArg> {
        &self.left_consts
    }

    /// Returns the substitution discovered for the right template's const
    /// parameters.
    pub fn right_consts(&self) -> &FxHashMap<ConstParamId, ConstArg> {
        &self.right_consts
    }
}

/// Matches `pattern` against the rigid `actual`, binding pattern parameters.
///
/// A parameter may appear several times; every occurrence must receive the same
/// type. This is the same rule as unification, minus inference variables: an
/// unresolved inference variable on the `actual` side makes the match fail,
/// because no decision can be made from it.
///
/// Identical templates that contain parameters still record one self-binding per
/// parameter, so callers always receive a complete substitution for the pattern.
pub fn match_template(
    ctxt: &TyCtxt,
    pattern: TyId,
    actual: TyId,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
) -> bool {
    let mut const_mapping = FxHashMap::default();
    match_template_with_consts(ctxt, pattern, actual, mapping, &mut const_mapping)
}

/// Matches `pattern` against the rigid `actual`, binding both type and const
/// parameters.
///
/// Const parameters bind like type parameters: every occurrence must receive the
/// same argument. Concrete arguments compare by scalar type and value.
pub fn match_template_with_consts(
    ctxt: &TyCtxt,
    pattern: TyId,
    actual: TyId,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
    const_mapping: &mut FxHashMap<ConstParamId, ConstArg>,
) -> bool {
    if pattern == actual && !ctxt.contains_param(pattern) {
        return true;
    }
    match (ctxt.kind(pattern), ctxt.kind(actual)) {
        (TyKind::Error, _) | (_, TyKind::Error) => true,
        (TyKind::Param(param), _) => match mapping.get(&param).copied() {
            Some(previous) => ctxt.same_type(previous, actual),
            None => {
                if matches!(ctxt.kind(actual), TyKind::Infer(_)) {
                    return false;
                }
                mapping.insert(param, actual);
                true
            }
        },
        (
            TyKind::Ref {
                kind: pattern_kind,
                pointee: pattern_pointee,
                ..
            },
            TyKind::Ref {
                kind: actual_kind,
                pointee: actual_pointee,
                ..
            },
        ) if pattern_kind == actual_kind => match_template_with_consts(
            ctxt,
            pattern_pointee,
            actual_pointee,
            mapping,
            const_mapping,
        ),
        (
            TyKind::RawPtr {
                kind: pattern_kind,
                pointee: pattern_pointee,
            },
            TyKind::RawPtr {
                kind: actual_kind,
                pointee: actual_pointee,
            },
        ) if pattern_kind == actual_kind => match_template_with_consts(
            ctxt,
            pattern_pointee,
            actual_pointee,
            mapping,
            const_mapping,
        ),
        (
            TyKind::Array {
                element: pattern_element,
                length: pattern_length,
            },
            TyKind::Array {
                element: actual_element,
                length: actual_length,
            },
        ) if match_const_arg(pattern_length, actual_length, const_mapping) => {
            match_template_with_consts(
                ctxt,
                pattern_element,
                actual_element,
                mapping,
                const_mapping,
            )
        }
        (
            TyKind::Slice {
                element: pattern_element,
            },
            TyKind::Slice {
                element: actual_element,
            },
        ) => match_template_with_consts(
            ctxt,
            pattern_element,
            actual_element,
            mapping,
            const_mapping,
        ),
        (TyKind::Tuple(pattern_tuple), TyKind::Tuple(actual_tuple)) => {
            let patterns = ctxt.tuple_elements(pattern_tuple);
            let actuals = ctxt.tuple_elements(actual_tuple);
            patterns.len() == actuals.len()
                && patterns.into_iter().zip(actuals).all(|(pattern, actual)| {
                    match_template_with_consts(ctxt, pattern, actual, mapping, const_mapping)
                })
        }
        (
            TyKind::Adt {
                adt: pattern_adt,
                args: pattern_args,
                ..
            },
            TyKind::Adt {
                adt: actual_adt,
                args: actual_args,
                ..
            },
        ) if pattern_adt == actual_adt => {
            let patterns = ctxt.substs_args(pattern_args);
            let actuals = ctxt.substs_args(actual_args);
            patterns.len() == actuals.len()
                && patterns.into_iter().zip(actuals).all(|(pattern, actual)| {
                    match_generic_arg_with_consts(ctxt, pattern, actual, mapping, const_mapping)
                })
        }
        (
            TyKind::Dyn {
                trait_def: pattern_trait,
                args: pattern_args,
                bindings: pattern_bindings,
                ..
            },
            TyKind::Dyn {
                trait_def: actual_trait,
                args: actual_args,
                bindings: actual_bindings,
                ..
            },
        ) if pattern_trait == actual_trait => {
            let patterns = ctxt.substs_args(pattern_args);
            let actuals = ctxt.substs_args(actual_args);
            patterns.len() == actuals.len()
                && patterns.into_iter().zip(actuals).all(|(pattern, actual)| {
                    match_generic_arg_with_consts(ctxt, pattern, actual, mapping, const_mapping)
                })
                && match_bindings_with_consts(
                    ctxt,
                    pattern_bindings,
                    actual_bindings,
                    mapping,
                    const_mapping,
                )
        }
        (
            TyKind::Projection {
                assoc: pattern_assoc,
                self_ty: pattern_self,
                args: pattern_args,
            },
            TyKind::Projection {
                assoc: actual_assoc,
                self_ty: actual_self,
                args: actual_args,
            },
        ) if pattern_assoc == actual_assoc => {
            let patterns = ctxt.substs_args(pattern_args);
            let actuals = ctxt.substs_args(actual_args);
            patterns.len() == actuals.len()
                && match_template_with_consts(
                    ctxt,
                    pattern_self,
                    actual_self,
                    mapping,
                    const_mapping,
                )
                && patterns.into_iter().zip(actuals).all(|(pattern, actual)| {
                    match_generic_arg_with_consts(ctxt, pattern, actual, mapping, const_mapping)
                })
        }
        _ => false,
    }
}

/// Matches one positional generic argument, binding type and const parameters.
pub fn match_generic_arg_with_consts(
    ctxt: &TyCtxt,
    pattern: GenericArg,
    actual: GenericArg,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
    const_mapping: &mut FxHashMap<ConstParamId, ConstArg>,
) -> bool {
    match (pattern, actual) {
        (GenericArg::Type(pattern), GenericArg::Type(actual)) => {
            match_template_with_consts(ctxt, pattern, actual, mapping, const_mapping)
        }
        (GenericArg::Const(pattern), GenericArg::Const(actual)) => {
            match_const_arg(pattern, actual, const_mapping)
        }
        _ => false,
    }
}

/// Matches one const argument, binding pattern const parameters.
///
/// A pattern parameter repeated in several positions must receive the same
/// argument, and a concrete mismatch rejects the match.
pub fn match_const_arg(
    pattern: ConstArg,
    actual: ConstArg,
    const_mapping: &mut FxHashMap<ConstParamId, ConstArg>,
) -> bool {
    if pattern == actual {
        return true;
    }
    match (pattern, actual) {
        (ConstArg::Error, _) | (_, ConstArg::Error) => true,
        (ConstArg::Infer(_) | ConstArg::Hole { .. }, _)
        | (_, ConstArg::Infer(_) | ConstArg::Hole { .. }) => false,
        (ConstArg::Param(param), actual) => match const_mapping.get(&param).copied() {
            Some(previous) => previous == actual,
            None => {
                const_mapping.insert(param, actual);
                true
            }
        },
        (
            ConstArg::Value {
                ty: pattern_ty,
                value: pattern_value,
            },
            ConstArg::Value {
                ty: actual_ty,
                value: actual_value,
            },
        ) => pattern_ty == actual_ty && pattern_value == actual_value,
        _ => false,
    }
}

/// Matches two canonical binding lists, key by key.
///
/// Both lists are sorted by definition, so entries line up only when the keys
/// agree. A binding the pattern constrains is matched like any other type, which
/// lets an implementation header parameter appear in it.
fn match_bindings_with_consts(
    ctxt: &TyCtxt,
    pattern: BindingsId,
    actual: BindingsId,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
    const_mapping: &mut FxHashMap<ConstParamId, ConstArg>,
) -> bool {
    let patterns = ctxt.bindings_entries(pattern);
    let actuals = ctxt.bindings_entries(actual);
    patterns.len() == actuals.len()
        && patterns.into_iter().zip(actuals).all(
            |((pattern_assoc, pattern_ty), (actual_assoc, actual_ty))| {
                pattern_assoc == actual_assoc
                    && match_template_with_consts(
                        ctxt,
                        pattern_ty,
                        actual_ty,
                        mapping,
                        const_mapping,
                    )
            },
        )
}

/// Unifies two templates, allowing parameters on both sides to be bound.
///
/// Returns the substitutions that make the templates equal, or `None` when no
/// instance can satisfy both. The two sides must declare disjoint parameters,
/// which holds when they come from different impl blocks.
pub fn unify_templates(ctxt: &TyCtxt, left: TyId, right: TyId) -> Option<TemplateMatch> {
    let mut unifier = TemplateUnifier::new(ctxt);
    unifier.unify(left, right).then(|| unifier.into_match())
}

/// Incremental template unification, for headers with several parts.
///
/// An impl header is a self type plus trait arguments. Checking them with one
/// unifier keeps a parameter that appears in both parts consistent.
pub struct TemplateUnifier<'a> {
    ctxt: &'a TyCtxt,
    matched: TemplateMatch,
}

impl<'a> TemplateUnifier<'a> {
    /// Creates an empty unifier over `ctxt`.
    pub fn new(ctxt: &'a TyCtxt) -> Self {
        Self {
            ctxt,
            matched: TemplateMatch::default(),
        }
    }

    /// Adds one equality constraint, returning `false` when it cannot hold.
    pub fn unify(&mut self, left: TyId, right: TyId) -> bool {
        self.unify_inner(left, right)
    }

    /// Adds one const equality constraint.
    pub fn unify_const_args(&mut self, left: ConstArg, right: ConstArg) -> bool {
        self.unify_const(left, right)
    }

    /// Adds one generic equality constraint.
    pub fn unify_generic_args(&mut self, left: GenericArg, right: GenericArg) -> bool {
        self.unify_arg(left, right)
    }

    /// Returns the accumulated substitutions.
    pub fn into_match(self) -> TemplateMatch {
        self.matched
    }
}

impl TemplateUnifier<'_> {
    /// Unifies two canonical binding lists, key by key.
    fn unify_bindings(&mut self, left: BindingsId, right: BindingsId) -> bool {
        let lefts = self.ctxt.bindings_entries(left);
        let rights = self.ctxt.bindings_entries(right);
        lefts.len() == rights.len()
            && lefts.into_iter().zip(rights).all(
                |((left_assoc, left_ty), (right_assoc, right_ty))| {
                    left_assoc == right_assoc && self.unify(left_ty, right_ty)
                },
            )
    }

    /// Returns whether a parameter with its declared `Sized` requirement may
    /// be instantiated with `ty`.
    ///
    /// A parameter declared `?Sized` accepts anything. A parameter that keeps
    /// the default `Sized` requirement cannot be bound to `str`, a slice, a
    /// or a trait object; that is what keeps `impl<T> Trait for *T` disjoint
    /// from `impl Trait for *[T]`. Two parameters still unify because their
    /// common instance can choose the argument that satisfies both.
    fn can_bind(&self, param: ParamTyId, ty: TyId) -> bool {
        if self.ctxt.param_sizedness(param) != crate::Sizedness::Sized {
            return true;
        }
        match self.ctxt.kind(ty) {
            TyKind::Param(_) => true,
            _ => self.ctxt.is_sized(ty),
        }
    }

    fn resolve_const(&self, value: ConstArg, left: bool) -> ConstArg {
        let map = if left {
            &self.matched.left_consts
        } else {
            &self.matched.right_consts
        };
        let mut current = value;
        let mut steps = 0usize;
        while let ConstArg::Param(param) = current {
            let Some(next) = map.get(&param).copied() else {
                break;
            };
            if next == current || steps > 64 {
                break;
            }
            current = next;
            steps += 1;
        }
        current
    }

    /// Unifies two const arguments, binding parameters on the matching side.
    fn unify_const(&mut self, left: ConstArg, right: ConstArg) -> bool {
        let left = self.resolve_const(left, true);
        let right = self.resolve_const(right, false);
        if left == right {
            return true;
        }
        match (left, right) {
            (ConstArg::Error, _) | (_, ConstArg::Error) => true,
            (ConstArg::Infer(_) | ConstArg::Hole { .. }, _)
            | (_, ConstArg::Infer(_) | ConstArg::Hole { .. }) => false,
            (ConstArg::Param(param), actual) => {
                self.matched.left_consts.insert(param, actual);
                true
            }
            (actual, ConstArg::Param(param)) => {
                self.matched.right_consts.insert(param, actual);
                true
            }
            (
                ConstArg::Value {
                    ty: left_ty,
                    value: left_value,
                },
                ConstArg::Value {
                    ty: right_ty,
                    value: right_value,
                },
            ) => self.ctxt.same_type(left_ty, right_ty) && left_value == right_value,
            (ConstArg::Unevaluated { .. }, _) | (_, ConstArg::Unevaluated { .. }) => false,
        }
    }

    fn unify_arg(&mut self, left: GenericArg, right: GenericArg) -> bool {
        match (left, right) {
            (GenericArg::Type(left), GenericArg::Type(right)) => self.unify(left, right),
            (GenericArg::Const(left), GenericArg::Const(right)) => self.unify_const(left, right),
            _ => false,
        }
    }

    fn resolve(&self, ty: TyId, left: bool) -> TyId {
        let map = if left {
            &self.matched.left
        } else {
            &self.matched.right
        };
        let mut current = ty;
        let mut steps = 0usize;
        while let TyKind::Param(param) = self.ctxt.kind(current) {
            let Some(next) = map.get(&param).copied() else {
                break;
            };
            if next == current || steps > 64 {
                break;
            }
            current = next;
            steps += 1;
        }
        current
    }

    fn unify_inner(&mut self, left: TyId, right: TyId) -> bool {
        let left = self.resolve(left, true);
        let right = self.resolve(right, false);
        if left == right {
            return true;
        }
        match (self.ctxt.kind(left), self.ctxt.kind(right)) {
            (TyKind::Error, _) | (_, TyKind::Error) => true,
            (TyKind::Param(left_param), _) if self.can_bind(left_param, right) => {
                self.matched.left.insert(left_param, right);
                true
            }
            (_, TyKind::Param(right_param)) if self.can_bind(right_param, left) => {
                self.matched.right.insert(right_param, left);
                true
            }
            (
                TyKind::Ref {
                    kind: left_kind,
                    pointee: left_pointee,
                    ..
                },
                TyKind::Ref {
                    kind: right_kind,
                    pointee: right_pointee,
                    ..
                },
            ) if left_kind == right_kind => self.unify(left_pointee, right_pointee),
            (
                TyKind::RawPtr {
                    kind: left_kind,
                    pointee: left_pointee,
                },
                TyKind::RawPtr {
                    kind: right_kind,
                    pointee: right_pointee,
                },
            ) if left_kind == right_kind => self.unify(left_pointee, right_pointee),
            (
                TyKind::Array {
                    element: left_element,
                    length: left_length,
                },
                TyKind::Array {
                    element: right_element,
                    length: right_length,
                },
            ) if self.unify_const(left_length, right_length) => {
                self.unify(left_element, right_element)
            }
            (
                TyKind::Slice {
                    element: left_element,
                },
                TyKind::Slice {
                    element: right_element,
                },
            ) => self.unify(left_element, right_element),
            (TyKind::Tuple(left_tuple), TyKind::Tuple(right_tuple)) => {
                let lefts = self.ctxt.tuple_elements(left_tuple);
                let rights = self.ctxt.tuple_elements(right_tuple);
                lefts.len() == rights.len()
                    && lefts
                        .into_iter()
                        .zip(rights)
                        .all(|(left, right)| self.unify(left, right))
            }
            (
                TyKind::Adt {
                    adt: left_adt,
                    args: left_args,
                    ..
                },
                TyKind::Adt {
                    adt: right_adt,
                    args: right_args,
                    ..
                },
            ) if left_adt == right_adt => {
                let lefts = self.ctxt.substs_args(left_args);
                let rights = self.ctxt.substs_args(right_args);
                lefts.len() == rights.len()
                    && lefts
                        .into_iter()
                        .zip(rights)
                        .all(|(left, right)| self.unify_arg(left, right))
            }
            (
                TyKind::Dyn {
                    trait_def: left_trait,
                    args: left_args,
                    bindings: left_bindings,
                    ..
                },
                TyKind::Dyn {
                    trait_def: right_trait,
                    args: right_args,
                    bindings: right_bindings,
                    ..
                },
            ) if left_trait == right_trait => {
                let lefts = self.ctxt.substs_args(left_args);
                let rights = self.ctxt.substs_args(right_args);
                lefts.len() == rights.len()
                    && lefts
                        .into_iter()
                        .zip(rights)
                        .all(|(left, right)| self.unify_arg(left, right))
                    && self.unify_bindings(left_bindings, right_bindings)
            }
            (
                TyKind::Projection {
                    assoc: left_assoc,
                    self_ty: left_self,
                    args: left_args,
                },
                TyKind::Projection {
                    assoc: right_assoc,
                    self_ty: right_self,
                    args: right_args,
                },
            ) if left_assoc == right_assoc => {
                let lefts = self.ctxt.substs_args(left_args);
                let rights = self.ctxt.substs_args(right_args);
                lefts.len() == rights.len()
                    && self.unify(left_self, right_self)
                    && lefts
                        .into_iter()
                        .zip(rights)
                        .all(|(left, right)| self.unify_arg(left, right))
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_hash::FxHashMap;
    use seal_symbol::Interner;

    use super::{match_template, unify_templates};
    use crate::generics::{AssocTypeDef, GenericParamDef, Generics, TraitDef};
    use crate::{ParamTyId, TyCtxt};

    fn def(index: u32) -> DefId {
        DefId::from_u32(index).expect("test definitions are small")
    }

    /// Declares `trait_name<T> { type Name; }` and returns the associated type
    /// and the trait's two parameter declarations.
    fn assoc_trait(
        ctxt: &TyCtxt,
        interner: &Interner,
        index: u32,
        trait_name: &str,
        assoc_name: &str,
    ) -> (DefId, ParamTyId, ParamTyId) {
        let owner = def(index);
        let self_param = ctxt.push_param(def(index + 1), owner, 0, interner.intern("Self"));
        let argument = ctxt.push_param(def(index + 2), owner, 1, interner.intern("T"));
        let assoc = def(index + 3);
        let assoc_generics = Generics::new(assoc, Some(owner), Vec::new());
        ctxt.insert_generics(assoc_generics.clone());
        ctxt.insert_trait_def(
            TraitDef::new(
                owner,
                interner.intern(trait_name),
                Generics::new(
                    owner,
                    None,
                    vec![
                        GenericParamDef::new(
                            def(index + 1),
                            self_param,
                            interner.intern("Self"),
                            0,
                        )
                        .as_self(),
                        GenericParamDef::new(def(index + 2), argument, interner.intern("T"), 1),
                    ],
                ),
                Vec::new(),
                Vec::new(),
            )
            .with_assoc_types(vec![AssocTypeDef::new(
                assoc,
                interner.intern(assoc_name),
                assoc_generics,
            )]),
        );
        (assoc, self_param, argument)
    }

    #[test]
    fn a_sized_parameter_does_not_bind_to_a_slice() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param = ctxt.push_param(def(0), def(1), 0, interner.intern("T"));
        let int = ctxt.int_ty(crate::IntTy::I32);
        let left = ctxt.ref_ty(ctxt.param_ty(param));
        let right = ctxt.ref_ty(ctxt.slice_ty(int));
        assert!(unify_templates(&ctxt, left, right).is_none());
    }

    #[test]
    fn an_unsized_parameter_binds_to_a_slice() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param = ctxt.push_param(def(0), def(1), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, crate::Sizedness::MaybeUnsized);
        let int = ctxt.int_ty(crate::IntTy::I32);
        let left = ctxt.ref_ty(ctxt.param_ty(param));
        let right = ctxt.ref_ty(ctxt.slice_ty(int));
        assert!(unify_templates(&ctxt, left, right).is_some());
    }

    #[test]
    fn a_projection_pattern_binds_parameters_in_its_parts() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (assoc, self_param, arg_param) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let int = ctxt.int_ty(crate::IntTy::I32);
        let bool_ty = ctxt.bool_ty();
        let pattern = ctxt.projection_ty(
            assoc,
            ctxt.param_ty(self_param),
            ctxt.substs(&[ctxt.param_ty(arg_param)]),
        );
        let actual = ctxt.projection_ty(assoc, int, ctxt.substs(&[bool_ty]));

        let mut mapping = FxHashMap::default();
        assert!(match_template(&ctxt, pattern, actual, &mut mapping));
        assert_eq!(mapping.get(&self_param).copied(), Some(int));
        assert_eq!(mapping.get(&arg_param).copied(), Some(bool_ty));
    }

    #[test]
    fn repeated_projection_parameters_must_agree() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (assoc, self_param, _) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let param_ty = ctxt.param_ty(self_param);
        let int = ctxt.int_ty(crate::IntTy::I32);
        let bool_ty = ctxt.bool_ty();
        let pattern = ctxt.projection_ty(assoc, param_ty, ctxt.substs(&[param_ty]));
        let actual = ctxt.projection_ty(assoc, int, ctxt.substs(&[bool_ty]));

        let mut mapping = FxHashMap::default();
        assert!(!match_template(&ctxt, pattern, actual, &mut mapping));
    }

    #[test]
    fn a_projection_pattern_does_not_match_an_inference_variable() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (assoc, self_param, _) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let mut infer = crate::InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pattern = ctxt.projection_ty(assoc, ctxt.param_ty(self_param), ctxt.empty_substs());
        let actual = ctxt.projection_ty(assoc, var, ctxt.empty_substs());

        let mut mapping = FxHashMap::default();
        assert!(!match_template(&ctxt, pattern, actual, &mut mapping));
    }

    #[test]
    fn projections_with_different_declarations_do_not_match() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (first, self_param, _) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let (second, _, _) = assoc_trait(&ctxt, &interner, 10, "Other", "B");
        let int = ctxt.int_ty(crate::IntTy::I32);
        let pattern = ctxt.projection_ty(first, ctxt.param_ty(self_param), ctxt.empty_substs());
        let actual = ctxt.projection_ty(second, int, ctxt.empty_substs());

        let mut mapping = FxHashMap::default();
        assert!(!match_template(&ctxt, pattern, actual, &mut mapping));
    }

    #[test]
    fn two_projections_unify_their_parameters() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (assoc, left_param, _) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let right_param = ctxt.push_param(def(100), def(101), 0, interner.intern("U"));
        let right_ty = ctxt.param_ty(right_param);
        let left = ctxt.projection_ty(assoc, ctxt.param_ty(left_param), ctxt.empty_substs());
        let right = ctxt.projection_ty(assoc, right_ty, ctxt.empty_substs());
        let matched = unify_templates(&ctxt, left, right).expect("projections unify");
        assert_eq!(matched.left().get(&left_param).copied(), Some(right_ty));
    }

    #[test]
    fn dyn_bindings_participate_in_matching() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (assoc, _, arg_param) = assoc_trait(&ctxt, &interner, 0, "Tr", "A");
        let trait_def = ctxt
            .assoc_type_trait(assoc)
            .expect("the trait is registered");
        let int = ctxt.int_ty(crate::IntTy::I32);
        let bool_ty = ctxt.bool_ty();
        let pattern = ctxt.dyn_ty_with(
            trait_def,
            ctxt.substs(&[int]),
            ctxt.bindings(&[(assoc, ctxt.param_ty(arg_param))]),
        );
        let actual = ctxt.dyn_ty_with(
            trait_def,
            ctxt.substs(&[int]),
            ctxt.bindings(&[(assoc, bool_ty)]),
        );
        let mut mapping = FxHashMap::default();
        assert!(match_template(&ctxt, pattern, actual, &mut mapping));
        assert_eq!(mapping.get(&arg_param).copied(), Some(bool_ty));
    }
}
