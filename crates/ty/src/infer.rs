//! Inference variables and unification.
//!
//! A variable starts unbound. Unification binds it to another type, and
//! resolution follows those bindings. Binding is the only operation that can
//! make two distinct types equal; no coercion happens here, so `i32` and `u32`
//! never unify.

use std::fmt;

use seal_index::IndexVec;

use crate::const_arg::{ConstArg, GenericArg};
use crate::ctxt::TyCtxt;
use crate::id::{BindingsId, ConstInferId, InferTyId, TyId};
use crate::kind::TyKind;

/// Holds the inference variables created for one body.
#[derive(Clone, Debug, Default)]
pub struct InferCtxt {
    /// The bound type of each variable, or `None` while it is unbound.
    ///
    /// Following bindings always terminates because binding performs an occurs
    /// check first.
    vars: IndexVec<InferTyId, Option<TyId>>,
    /// The bound value of each const variable, or `None` while unbound.
    const_vars: IndexVec<ConstInferId, Option<ConstArg>>,
}

impl InferCtxt {
    /// Creates a table with no variables.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a fresh, unbound type variable and returns the type standing for
    /// it.
    pub fn fresh_ty_var(&mut self, ctxt: &TyCtxt) -> TyId {
        let var = self.vars.push(None);
        ctxt.infer_ty(var)
    }

    /// Creates a fresh, unbound const variable.
    pub fn fresh_const_var(&mut self) -> ConstArg {
        let var = self.const_vars.push(None);
        ConstArg::Infer(var)
    }

    /// Resolves one const argument through variable bindings.
    pub fn resolve_const_shallow(&mut self, value: ConstArg) -> ConstArg {
        let mut current = value;
        let mut steps = 0usize;
        loop {
            let ConstArg::Infer(var) = current else {
                return current;
            };
            match self.const_vars[var] {
                Some(next) if steps <= 64 => {
                    self.const_vars[var] = Some(next);
                    current = next;
                    steps += 1;
                }
                _ => return current,
            }
        }
    }

    /// Resolves every const variable inside one const argument.
    pub fn resolve_const_deep(&mut self, value: ConstArg) -> ConstArg {
        self.resolve_const_shallow(value)
    }

    /// Resolves variables inside a const argument, including the arguments of
    /// an unevaluated expression, and turns a written hole into a fresh
    /// inference variable.
    pub fn resolve_const_deep_in(&mut self, ctxt: &TyCtxt, value: ConstArg) -> ConstArg {
        match self.resolve_const_shallow(value) {
            ConstArg::Hole { .. } => self.fresh_const_var(),
            ConstArg::Unevaluated { def, args } => {
                let (resolved, _) = self.resolve_generic_args_deep(ctxt, args);
                ConstArg::Unevaluated {
                    def,
                    args: resolved,
                }
            }
            other => other,
        }
    }

    /// Returns the number of variables created so far.
    pub fn len(&self) -> usize {
        self.vars.len()
    }

    /// Returns `true` if no variable has been created.
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    /// Follows bindings until it reaches an unbound variable or a concrete type,
    /// compressing the path on the way.
    pub fn resolve_shallow(&mut self, ctxt: &TyCtxt, ty: TyId) -> TyId {
        let root = self.root(ctxt, ty);
        let mut current = ty;
        while current != root {
            match ctxt.kind(current) {
                TyKind::Infer(var) => match self.vars[var] {
                    Some(next) => {
                        self.vars[var] = Some(root);
                        current = next;
                    }
                    // An unbound variable is the root, so `current == root` and
                    // the loop condition would have stopped already.
                    None => break,
                },
                _ => break,
            }
        }
        root
    }

    /// Unifies `expected` with `found`, binding variables as needed.
    ///
    /// Returns `Ok(())` when the types are already equal or can be made equal by
    /// binding variables. The error type reports the first conflict; callers stop
    /// at the first error rather than continuing with a partially bound table.
    pub fn unify(&mut self, ctxt: &TyCtxt, expected: TyId, found: TyId) -> Result<(), UnifyError> {
        let expected = self.resolve_shallow(ctxt, expected);
        let found = self.resolve_shallow(ctxt, found);
        if expected == found {
            return Ok(());
        }
        match (ctxt.kind(expected), ctxt.kind(found)) {
            // An error type already produced its diagnostic; absorbing the other
            // side prevents that single error from cascading.
            (TyKind::Error, _) | (_, TyKind::Error) => Ok(()),
            (TyKind::Infer(var), _) => self.bind(ctxt, var, found),
            (_, TyKind::Infer(var)) => self.bind(ctxt, var, expected),
            (
                TyKind::Ref {
                    kind: expected_kind,
                    pointee: expected,
                    ..
                },
                TyKind::Ref {
                    kind: found_kind,
                    pointee: found,
                    ..
                },
            ) if expected_kind == found_kind => self.unify(ctxt, expected, found),
            (
                TyKind::RawPtr {
                    kind: expected_kind,
                    pointee: expected,
                },
                TyKind::RawPtr {
                    kind: found_kind,
                    pointee: found,
                },
            ) if expected_kind == found_kind => self.unify(ctxt, expected, found),
            (
                TyKind::Array {
                    element: expected_element,
                    length: expected_length,
                },
                TyKind::Array {
                    element: found_element,
                    length: found_length,
                },
            ) => {
                self.unify_const(ctxt, expected_length, found_length)?;
                self.unify(ctxt, expected_element, found_element)
            }
            (
                TyKind::Slice {
                    element: expected_element,
                },
                TyKind::Slice {
                    element: found_element,
                },
            ) => self.unify(ctxt, expected_element, found_element),
            (TyKind::Tuple(expected_tuple), TyKind::Tuple(found_tuple)) => {
                let expected_elements = ctxt.tuple_elements(expected_tuple);
                let found_elements = ctxt.tuple_elements(found_tuple);
                if expected_elements.len() != found_elements.len() {
                    return Err(UnifyError::Mismatch { expected, found });
                }
                for (expected_element, found_element) in
                    expected_elements.into_iter().zip(found_elements)
                {
                    self.unify(ctxt, expected_element, found_element)?;
                }
                Ok(())
            }
            (
                TyKind::Adt {
                    adt: expected_adt,
                    args: expected_args,
                    ..
                },
                TyKind::Adt {
                    adt: found_adt,
                    args: found_args,
                    ..
                },
            ) if expected_adt == found_adt => {
                let expected_arguments = ctxt.substs_args(expected_args);
                let found_arguments = ctxt.substs_args(found_args);
                if expected_arguments.len() != found_arguments.len() {
                    return Err(UnifyError::Mismatch { expected, found });
                }
                for (expected_argument, found_argument) in
                    expected_arguments.into_iter().zip(found_arguments)
                {
                    self.unify_generic(ctxt, expected_argument, found_argument)?;
                }
                Ok(())
            }
            (
                TyKind::Dyn {
                    trait_def: expected_trait,
                    args: expected_args,
                    bindings: expected_bindings,
                    ..
                },
                TyKind::Dyn {
                    trait_def: found_trait,
                    args: found_args,
                    bindings: found_bindings,
                    ..
                },
            ) if expected_trait == found_trait => {
                let expected_arguments = ctxt.substs_args(expected_args);
                let found_arguments = ctxt.substs_args(found_args);
                if expected_arguments.len() != found_arguments.len() {
                    return Err(UnifyError::Mismatch { expected, found });
                }
                for (expected_argument, found_argument) in
                    expected_arguments.into_iter().zip(found_arguments)
                {
                    self.unify_generic(ctxt, expected_argument, found_argument)?;
                }
                self.unify_bindings(ctxt, expected_bindings, found_bindings)?;
                Ok(())
            }
            (
                TyKind::Projection {
                    assoc: expected_assoc,
                    self_ty: expected_self,
                    args: expected_args,
                },
                TyKind::Projection {
                    assoc: found_assoc,
                    self_ty: found_self,
                    args: found_args,
                },
            ) if expected_assoc == found_assoc => {
                let expected_arguments = ctxt.substs_args(expected_args);
                let found_arguments = ctxt.substs_args(found_args);
                if expected_arguments.len() != found_arguments.len() {
                    return Err(UnifyError::Mismatch { expected, found });
                }
                self.unify(ctxt, expected_self, found_self)?;
                for (expected_argument, found_argument) in
                    expected_arguments.into_iter().zip(found_arguments)
                {
                    self.unify_generic(ctxt, expected_argument, found_argument)?;
                }
                Ok(())
            }
            (TyKind::Param(expected_param), TyKind::Param(found_param))
                if expected_param == found_param =>
            {
                Ok(())
            }
            _ => Err(UnifyError::Mismatch { expected, found }),
        }
    }

    /// Unifies one positional generic argument.
    pub fn unify_generic(
        &mut self,
        ctxt: &TyCtxt,
        expected: GenericArg,
        found: GenericArg,
    ) -> Result<(), UnifyError> {
        match (expected, found) {
            (GenericArg::Type(expected), GenericArg::Type(found)) => {
                self.unify(ctxt, expected, found)
            }
            (GenericArg::Const(expected), GenericArg::Const(found)) => {
                self.unify_const(ctxt, expected, found)
            }
            (GenericArg::Type(_), GenericArg::Const(_))
            | (GenericArg::Const(_), GenericArg::Type(_)) => {
                Err(UnifyError::KindMismatch { expected, found })
            }
        }
    }

    /// Unifies two const arguments, binding const variables as needed.
    pub fn unify_const(
        &mut self,
        ctxt: &TyCtxt,
        expected: ConstArg,
        found: ConstArg,
    ) -> Result<(), UnifyError> {
        let expected = self.resolve_const_shallow(expected);
        let found = self.resolve_const_shallow(found);
        if expected == found {
            return Ok(());
        }
        match (expected, found) {
            (ConstArg::Error, _) | (_, ConstArg::Error) => Ok(()),
            (ConstArg::Infer(var), other) | (other, ConstArg::Infer(var)) => {
                self.const_vars[var] = Some(other);
                Ok(())
            }
            (
                ConstArg::Value {
                    ty: expected_ty,
                    value: expected_value,
                },
                ConstArg::Value {
                    ty: found_ty,
                    value: found_value,
                },
            ) if expected_value == found_value && ctxt.same_type(expected_ty, found_ty) => Ok(()),
            _ => Err(UnifyError::ConstMismatch { expected, found }),
        }
    }

    /// Replaces every bound variable inside `ty`, rebuilding pointer types when
    /// their pointee resolves to something else.
    ///
    /// Unbound variables stay as they are, so callers can report them as
    /// ambiguous.
    pub fn resolve_deep(&mut self, ctxt: &TyCtxt, ty: TyId) -> TyId {
        let shallow = self.resolve_shallow(ctxt, ty);
        match ctxt.kind(shallow) {
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                let resolved = self.resolve_deep(ctxt, pointee);
                if resolved != pointee {
                    return ctxt.ref_ty_with_region(kind, region, resolved);
                }
            }
            TyKind::RawPtr { kind, pointee } => {
                let resolved = self.resolve_deep(ctxt, pointee);
                if resolved != pointee {
                    return ctxt.raw_ptr_ty_with(kind, resolved);
                }
            }
            TyKind::Array { element, length } => {
                let resolved = self.resolve_deep(ctxt, element);
                let resolved_length = self.resolve_const_deep_in(ctxt, length);
                if resolved != element || resolved_length != length {
                    return ctxt.array_ty_with(resolved, resolved_length);
                }
            }
            TyKind::Slice { element } => {
                let resolved = self.resolve_deep(ctxt, element);
                if resolved != element {
                    return ctxt.slice_ty(resolved);
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = ctxt.tuple_elements(tuple);
                let mut changed = false;
                let resolved: Vec<TyId> = elements
                    .iter()
                    .map(|element| {
                        let resolved = self.resolve_deep(ctxt, *element);
                        changed |= resolved != *element;
                        resolved
                    })
                    .collect();
                if changed {
                    return ctxt.tuple_ty(&resolved);
                }
            }
            TyKind::Adt { adt, args, regions } => {
                let (resolved, changed) = self.resolve_generic_args_deep(ctxt, args);
                if changed {
                    return ctxt.adt_ty_with_regions(adt, resolved, regions);
                }
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions,
                region,
            } => {
                let (resolved, mut changed) = self.resolve_generic_args_deep(ctxt, args);
                let bindings = self.resolve_bindings_deep(ctxt, bindings, &mut changed);
                if changed {
                    return ctxt
                        .dyn_ty_with_regions(trait_def, resolved, bindings, regions, region);
                }
            }
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                let resolved_self = self.resolve_deep(ctxt, self_ty);
                let (resolved, mut changed) = self.resolve_generic_args_deep(ctxt, args);
                changed |= resolved_self != self_ty;
                if changed {
                    return ctxt.projection_ty(assoc, resolved_self, resolved);
                }
            }
            _ => {}
        }
        shallow
    }

    /// Resolves every variable inside one substitution, reporting whether any
    /// argument changed.
    fn resolve_generic_args_deep(
        &mut self,
        ctxt: &TyCtxt,
        args: crate::SubstsId,
    ) -> (crate::SubstsId, bool) {
        let arguments = ctxt.substs_args(args);
        let mut changed = false;
        let resolved: Vec<GenericArg> = arguments
            .iter()
            .map(|argument| match argument {
                GenericArg::Type(ty) => {
                    let resolved = self.resolve_deep(ctxt, *ty);
                    changed |= resolved != *ty;
                    GenericArg::Type(resolved)
                }
                GenericArg::Const(value) => {
                    let resolved = self.resolve_const_deep_in(ctxt, *value);
                    changed |= resolved != *value;
                    GenericArg::Const(resolved)
                }
            })
            .collect();
        let args = if changed {
            ctxt.generic_substs(&resolved)
        } else {
            args
        };
        (args, changed)
    }

    /// Resolves the types of one binding list, reporting whether any changed.
    fn resolve_bindings_deep(
        &mut self,
        ctxt: &TyCtxt,
        bindings: BindingsId,
        changed: &mut bool,
    ) -> BindingsId {
        if bindings == BindingsId::EMPTY {
            return bindings;
        }
        let entries = ctxt.bindings_entries(bindings);
        let mut list_changed = false;
        let resolved: Vec<(seal_def::DefId, TyId)> = entries
            .iter()
            .map(|(assoc, ty)| {
                let resolved = self.resolve_deep(ctxt, *ty);
                list_changed |= resolved != *ty;
                (*assoc, resolved)
            })
            .collect();
        *changed |= list_changed;
        if list_changed {
            ctxt.bindings(&resolved)
        } else {
            bindings
        }
    }

    /// Unifies two canonical binding lists, key by key.
    fn unify_bindings(
        &mut self,
        ctxt: &TyCtxt,
        expected: BindingsId,
        found: BindingsId,
    ) -> Result<(), UnifyError> {
        let expected_entries = ctxt.bindings_entries(expected);
        let found_entries = ctxt.bindings_entries(found);
        if expected_entries.len() != found_entries.len() {
            return Err(UnifyError::Mismatch {
                expected: ctxt.error_ty(),
                found: ctxt.error_ty(),
            });
        }
        for ((expected_assoc, expected_ty), (found_assoc, found_ty)) in
            expected_entries.into_iter().zip(found_entries)
        {
            if expected_assoc != found_assoc {
                return Err(UnifyError::Mismatch {
                    expected: expected_ty,
                    found: found_ty,
                });
            }
            self.unify(ctxt, expected_ty, found_ty)?;
        }
        Ok(())
    }

    /// Returns the final type reachable from `ty` by following bindings.
    fn root(&self, ctxt: &TyCtxt, ty: TyId) -> TyId {
        let mut current = ty;
        loop {
            match ctxt.kind(current) {
                TyKind::Infer(var) => match self.vars[var] {
                    Some(next) => current = next,
                    None => return current,
                },
                _ => return current,
            }
        }
    }

    /// Binds `var` to `ty` unless that would make the variable contain itself.
    fn bind(&mut self, ctxt: &TyCtxt, var: InferTyId, ty: TyId) -> Result<(), UnifyError> {
        let ty = self.resolve_shallow(ctxt, ty);
        if self.occurs(ctxt, var, ty) {
            return Err(UnifyError::Occurs { variable: var, ty });
        }
        self.vars[var] = Some(ty);
        Ok(())
    }

    /// Returns `true` when `var` appears inside `ty`.
    fn occurs(&mut self, ctxt: &TyCtxt, var: InferTyId, ty: TyId) -> bool {
        let ty = self.resolve_shallow(ctxt, ty);
        match ctxt.kind(ty) {
            TyKind::Infer(other) => other == var,
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.occurs(ctxt, var, pointee)
            }
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.occurs(ctxt, var, element)
            }
            TyKind::Tuple(tuple) => ctxt
                .tuple_elements(tuple)
                .into_iter()
                .any(|element| self.occurs(ctxt, var, element)),
            TyKind::Adt { args, .. } => ctxt
                .type_args(args)
                .into_iter()
                .any(|argument| self.occurs(ctxt, var, argument)),
            TyKind::Dyn { args, bindings, .. } => {
                ctxt.type_args(args)
                    .into_iter()
                    .any(|argument| self.occurs(ctxt, var, argument))
                    || ctxt
                        .bindings_entries(bindings)
                        .into_iter()
                        .any(|(_, ty)| self.occurs(ctxt, var, ty))
            }
            TyKind::Projection { self_ty, args, .. } => {
                self.occurs(ctxt, var, self_ty)
                    || ctxt
                        .type_args(args)
                        .into_iter()
                        .any(|argument| self.occurs(ctxt, var, argument))
            }
            _ => false,
        }
    }
}

/// Why two types could not be made equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnifyError {
    /// The types are distinct and neither is an inference variable.
    Mismatch {
        /// The type the context required.
        expected: TyId,
        /// The type actually found.
        found: TyId,
    },
    /// An inference variable would have to contain itself, which would make the
    /// type infinite.
    Occurs {
        /// The variable that would become recursive.
        variable: InferTyId,
        /// The type that mentions it.
        ty: TyId,
    },
    /// Two const arguments are distinct and neither is an inference variable.
    ConstMismatch {
        /// The required argument.
        expected: ConstArg,
        /// The argument actually found.
        found: ConstArg,
    },
    /// A type argument was written where a const argument was required, or the
    /// reverse.
    KindMismatch {
        /// The required argument.
        expected: GenericArg,
        /// The argument actually found.
        found: GenericArg,
    },
}

impl fmt::Display for UnifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mismatch { expected, found } => {
                write!(f, "cannot unify `{expected:?}` with `{found:?}`")
            }
            Self::Occurs { variable, ty } => {
                write!(f, "inference variable `{variable:?}` occurs in `{ty:?}`")
            }
            Self::ConstMismatch { expected, found } => {
                write!(f, "cannot unify const `{expected:?}` with `{found:?}`")
            }
            Self::KindMismatch { expected, found } => {
                write!(
                    f,
                    "generic argument kind mismatch: `{expected:?}` and `{found:?}`"
                )
            }
        }
    }
}

impl std::error::Error for UnifyError {}

#[cfg(test)]
mod tests {
    use seal_def::DefId;

    use super::{InferCtxt, UnifyError};
    use crate::TyCtxt;
    use crate::kind::{IntTy, TyKind, UintTy};

    #[test]
    fn fresh_variables_are_distinct() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let first = infer.fresh_ty_var(&ctxt);
        let second = infer.fresh_ty_var(&ctxt);
        assert_ne!(first, second);
        assert_eq!(infer.len(), 2);
        assert!(!infer.is_empty());
        assert!(matches!(ctxt.kind(first), TyKind::Infer(_)));
    }

    #[test]
    fn a_variable_unifies_with_a_concrete_type() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        infer.unify(&ctxt, var, int).expect("variable unifies");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);
        assert_eq!(infer.resolve_deep(&ctxt, var), int);
    }

    #[test]
    fn two_variables_unify_and_share_the_binding() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let first = infer.fresh_ty_var(&ctxt);
        let second = infer.fresh_ty_var(&ctxt);
        let uint = ctxt.uint_ty(UintTy::U64);

        infer.unify(&ctxt, first, second).expect("variables unify");
        infer.unify(&ctxt, second, uint).expect("variable binds");
        assert_eq!(infer.resolve_shallow(&ctxt, first), uint);
        assert_eq!(infer.resolve_shallow(&ctxt, second), uint);
    }

    #[test]
    fn distinct_scalars_do_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let uint = ctxt.uint_ty(UintTy::U32);
        let error = infer.unify(&ctxt, int, uint).expect_err("no coercion");
        assert_eq!(
            error,
            UnifyError::Mismatch {
                expected: int,
                found: uint
            }
        );
        assert!(error.to_string().contains("cannot unify"));
    }

    #[test]
    fn integer_widths_do_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let i8_ty = ctxt.int_ty(IntTy::I8);
        let i64_ty = ctxt.int_ty(IntTy::I64);
        assert!(infer.unify(&ctxt, i8_ty, i64_ty).is_err());
    }

    #[test]
    fn references_unify_structurally() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointee = ctxt.int_ty(IntTy::I32);
        let pointer = ctxt.ref_ty(var);
        let expected = ctxt.ref_ty(pointee);

        infer
            .unify(&ctxt, pointer, expected)
            .expect("pointees unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), pointee);
    }

    #[test]
    fn reference_to_different_scalars_does_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let i32_ty = ctxt.int_ty(IntTy::I32);
        let i64_ty = ctxt.int_ty(IntTy::I64);
        let left = ctxt.ref_ty(i32_ty);
        let right = ctxt.ref_ty(i64_ty);
        let error = infer
            .unify(&ctxt, left, right)
            .expect_err("pointees differ");
        assert!(matches!(error, UnifyError::Mismatch { .. }));
    }

    #[test]
    fn reference_kinds_do_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let shared = ctxt.ref_ty(int);
        let exclusive = ctxt.mut_ref_ty(int);
        assert!(matches!(
            infer.unify(&ctxt, shared, exclusive),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn a_variable_cannot_contain_itself() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointer = ctxt.ref_ty(var);
        let error = infer
            .unify(&ctxt, var, pointer)
            .expect_err("occurs check must reject");
        match error {
            UnifyError::Occurs { variable, ty } => {
                assert_eq!(variable.index(), 0);
                assert_eq!(ty, pointer);
            }
            other => panic!("expected an occurs-check error, got {other:?}"),
        }
        assert_eq!(infer.resolve_shallow(&ctxt, var), var);
    }

    #[test]
    fn the_occurs_check_looks_through_nested_references() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let nested = ctxt.ref_ty(var);
        let inner = ctxt.ref_ty(nested);
        assert!(matches!(
            infer.unify(&ctxt, var, inner),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn the_error_type_absorbs_any_other() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let error_ty = ctxt.error_ty();
        let int = ctxt.int_ty(IntTy::I32);
        infer.unify(&ctxt, error_ty, int).expect("recovery absorbs");
        infer
            .unify(&ctxt, int, error_ty)
            .expect("recovery is symmetric");
        assert_eq!(infer.resolve_shallow(&ctxt, int), int);
    }

    #[test]
    fn deep_resolution_rebuilds_pointer_types() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointer = ctxt.ref_ty(var);
        let pointee = ctxt.char_ty();
        infer.unify(&ctxt, var, pointee).expect("variable binds");

        let resolved = infer.resolve_deep(&ctxt, pointer);
        let expected = ctxt.ref_ty(pointee);
        assert_eq!(resolved, expected);
        assert_eq!(infer.resolve_deep(&ctxt, expected), expected);
    }

    #[test]
    fn deep_resolution_leaves_unbound_variables_alone() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointer = ctxt.ref_ty(var);
        assert_eq!(infer.resolve_deep(&ctxt, pointer), pointer);
    }

    #[test]
    fn resolution_compresses_chains() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let first = infer.fresh_ty_var(&ctxt);
        let second = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);

        infer.unify(&ctxt, first, second).expect("variables unify");
        infer.unify(&ctxt, second, int).expect("second binds");
        assert_eq!(infer.resolve_shallow(&ctxt, first), int);
        assert_eq!(
            infer.vars[crate::InferTyId::from_u32(0).unwrap()],
            Some(int)
        );
    }

    #[test]
    fn unifying_a_type_with_itself_is_a_no_op() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let unit = ctxt.unit_ty();
        infer.unify(&ctxt, int, int).expect("identical types unify");
        infer.unify(&ctxt, unit, unit).expect("unit unifies");
    }

    #[test]
    fn tuples_unify_element_wise_and_keep_their_arity() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        infer
            .unify(
                &ctxt,
                ctxt.tuple_ty(&[var, ctxt.bool_ty()]),
                ctxt.tuple_ty(&[int, ctxt.bool_ty()]),
            )
            .expect("elements unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);

        let error = infer
            .unify(&ctxt, ctxt.tuple_ty(&[int]), ctxt.tuple_ty(&[int, int]))
            .expect_err("arity is part of the type");
        assert!(matches!(error, UnifyError::Mismatch { .. }));
    }

    #[test]
    fn the_occurs_check_looks_through_tuples() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let tuple = ctxt.tuple_ty(&[ctxt.bool_ty(), var]);
        assert!(matches!(
            infer.unify(&ctxt, var, tuple),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn deep_resolution_rebuilds_tuple_types() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let tuple = ctxt.tuple_ty(&[var, ctxt.bool_ty()]);
        let int = ctxt.int_ty(IntTy::I32);
        infer.unify(&ctxt, var, int).expect("variable binds");
        assert_eq!(
            infer.resolve_deep(&ctxt, tuple),
            ctxt.tuple_ty(&[int, ctxt.bool_ty()])
        );
    }

    #[test]
    fn raw_pointers_unify_their_pointees() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        infer
            .unify(&ctxt, ctxt.raw_ptr_ty(var), ctxt.raw_ptr_ty(int))
            .expect("read-only pointees unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);

        let var = infer.fresh_ty_var(&ctxt);
        let flag = ctxt.bool_ty();
        infer
            .unify(&ctxt, ctxt.raw_mut_ptr_ty(var), ctxt.raw_mut_ptr_ty(flag))
            .expect("mutable pointees unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), flag);
    }

    #[test]
    fn raw_pointer_kinds_do_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        assert!(matches!(
            infer.unify(&ctxt, ctxt.raw_ptr_ty(int), ctxt.raw_mut_ptr_ty(int)),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn the_occurs_check_looks_through_raw_pointers() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointer = ctxt.raw_ptr_ty(var);
        assert!(matches!(
            infer.unify(&ctxt, var, pointer),
            Err(UnifyError::Occurs { .. })
        ));
        assert_eq!(infer.resolve_shallow(&ctxt, var), var);
    }

    #[test]
    fn deep_resolution_rebuilds_raw_pointer_types() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let pointer = ctxt.raw_mut_ptr_ty(var);
        let int = ctxt.int_ty(IntTy::I32);
        infer.unify(&ctxt, var, int).expect("variable binds");
        assert_eq!(infer.resolve_deep(&ctxt, pointer), ctxt.raw_mut_ptr_ty(int));
    }

    #[test]
    fn arrays_unify_element_wise_and_keep_their_length() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        infer
            .unify(&ctxt, ctxt.array_ty(var, 3), ctxt.array_ty(int, 3))
            .expect("elements unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);

        let error = infer
            .unify(&ctxt, ctxt.array_ty(int, 2), ctxt.array_ty(int, 3))
            .expect_err("lengths are part of the type");
        assert!(matches!(error, UnifyError::ConstMismatch { .. }));
    }

    #[test]
    fn the_occurs_check_looks_through_arrays() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let array = ctxt.array_ty(var, 1);
        assert!(matches!(
            infer.unify(&ctxt, var, array),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn deep_resolution_rebuilds_array_types() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        let array = ctxt.array_ty(var, 2);
        let int = ctxt.int_ty(IntTy::I32);
        infer.unify(&ctxt, var, int).expect("variable binds");
        assert_eq!(infer.resolve_deep(&ctxt, array), ctxt.array_ty(int, 2));
    }

    #[test]
    fn projections_unify_structurally() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let assoc = DefId::from_u32(20).expect("small definition");
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        let expected = ctxt.projection_ty(assoc, var, ctxt.empty_substs());
        let found = ctxt.projection_ty(assoc, int, ctxt.empty_substs());

        infer
            .unify(&ctxt, expected, found)
            .expect("the self types unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);
    }

    #[test]
    fn projections_with_different_parts_do_not_unify() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let first = DefId::from_u32(20).expect("small definition");
        let second = DefId::from_u32(21).expect("small definition");
        let int = ctxt.int_ty(IntTy::I32);
        let bool_ty = ctxt.bool_ty();

        let different_assoc = infer.unify(
            &ctxt,
            ctxt.projection_ty(first, int, ctxt.empty_substs()),
            ctxt.projection_ty(second, int, ctxt.empty_substs()),
        );
        assert!(matches!(different_assoc, Err(UnifyError::Mismatch { .. })));

        let different_self = infer.unify(
            &ctxt,
            ctxt.projection_ty(first, int, ctxt.empty_substs()),
            ctxt.projection_ty(first, bool_ty, ctxt.empty_substs()),
        );
        assert!(matches!(different_self, Err(UnifyError::Mismatch { .. })));

        let different_args = infer.unify(
            &ctxt,
            ctxt.projection_ty(first, int, ctxt.substs(&[int])),
            ctxt.projection_ty(first, int, ctxt.substs(&[bool_ty])),
        );
        assert!(matches!(different_args, Err(UnifyError::Mismatch { .. })));

        let different_arity = infer.unify(
            &ctxt,
            ctxt.projection_ty(first, int, ctxt.empty_substs()),
            ctxt.projection_ty(first, int, ctxt.substs(&[int])),
        );
        assert!(matches!(different_arity, Err(UnifyError::Mismatch { .. })));
    }

    #[test]
    fn a_variable_binds_to_a_projection() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let assoc = DefId::from_u32(20).expect("small definition");
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        let projection = ctxt.projection_ty(assoc, int, ctxt.empty_substs());

        infer
            .unify(&ctxt, var, projection)
            .expect("a variable may stand for a projection");
        assert_eq!(infer.resolve_shallow(&ctxt, var), projection);
        assert_eq!(infer.resolve_deep(&ctxt, projection), projection);
    }

    #[test]
    fn deep_resolution_rebuilds_projection_types() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let assoc = DefId::from_u32(20).expect("small definition");
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        let projection = ctxt.projection_ty(assoc, var, ctxt.substs(&[var]));
        infer.unify(&ctxt, var, int).expect("variable binds");

        let expected = ctxt.projection_ty(assoc, int, ctxt.substs(&[int]));
        assert_eq!(infer.resolve_deep(&ctxt, projection), expected);
    }

    #[test]
    fn the_occurs_check_looks_through_projections() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let assoc = DefId::from_u32(20).expect("small definition");
        let var = infer.fresh_ty_var(&ctxt);
        let projection = ctxt.projection_ty(assoc, var, ctxt.empty_substs());
        assert!(matches!(
            infer.unify(&ctxt, var, projection),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn trait_object_bindings_unify_key_by_key() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let trait_def = DefId::from_u32(20).expect("small definition");
        let assoc = DefId::from_u32(21).expect("small definition");
        let var = infer.fresh_ty_var(&ctxt);
        let int = ctxt.int_ty(IntTy::I32);
        let expected = ctxt.dyn_ty_with(
            trait_def,
            ctxt.empty_substs(),
            ctxt.bindings(&[(assoc, var)]),
        );
        let found = ctxt.dyn_ty_with(
            trait_def,
            ctxt.empty_substs(),
            ctxt.bindings(&[(assoc, int)]),
        );
        infer
            .unify(&ctxt, expected, found)
            .expect("the binding types unify");
        assert_eq!(infer.resolve_shallow(&ctxt, var), int);

        let missing = ctxt.dyn_ty_with(trait_def, ctxt.empty_substs(), ctxt.empty_bindings());
        assert!(matches!(
            infer.unify(&ctxt, expected, missing),
            Err(UnifyError::Mismatch { .. })
        ));
    }
}
