//! Equality dispatch and comparability rules for `==` and `!=`.
//!
//! A type that implements `core::cmp::PartialEq` owns its comparison, so the
//! operator calls the implementation and the result is whatever `eq` (or `ne`)
//! answers. Every other type keeps the structural comparison: two values of a
//! type without an implementation are equal when every value they can hold is
//! comparable — scalars, `char`, `bool`, the unit type, aggregates of comparable
//! values, and the contents of `*str` and `*[T]`. Thin references are excluded
//! from the structural path because their only available comparison is the
//! address, which is almost never what the program means, and trait objects
//! because the concrete type is erased.

use seal_ast::BinaryOp;
use seal_def::DefId;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{AdtKind, RefKind, TyId, TyKind};

use super::Checker;
use crate::results::{EqualityCall, ReceiverAdjust};

/// Why a type has no equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotComparable {
    /// A thin reference would compare addresses instead of values.
    ThinReference,
    /// A trait object erases the concrete type.
    TraitObject,
    /// A type parameter has no known representation.
    Parameter,
    /// An associated type has no known representation before its implementation
    /// is selected.
    Projection,
    /// A function pointer compares addresses, which Seal does not expose.
    FunctionPointer,
    /// A union has no tag, so no field set defines its equality.
    Union,
    /// A field, array element, or slice element of this type is not comparable.
    Value(TyId),
}

/// The name of the trait whose implementation an equality operator calls.
const PARTIAL_EQ: &str = "PartialEq";

/// The name of the comparison method `==` calls.
const EQ: &str = "eq";

/// The name of the comparison method `!=` calls when the implementation
/// declares it.
const NE: &str = "ne";

impl Checker<'_> {
    /// Returns the `core::cmp::PartialEq` implementation that compares `ty`.
    ///
    /// A concrete type answers with the trait reference of its implementation; a
    /// type parameter answers with the trait reference of its bound. `None`
    /// means the type has no comparison of its own, so the operator keeps the
    /// structural rule.
    pub(super) fn equality_implementation(&mut self, ty: TyId) -> Option<DefId> {
        let name = self.interner.intern(PARTIAL_EQ);
        for implementation in self.hir.ty_ctxt().trait_impls_matching(ty) {
            let trait_def = implementation.trait_ref.trait_def;
            if self.hir.definitions().name(trait_def) == name && self.is_core_partial_eq(trait_def)
            {
                return Some(trait_def);
            }
        }
        let TyKind::Param(param) = self.hir.ty_ctxt().kind(ty) else {
            return None;
        };
        self.visible_traits(param)
            .into_iter()
            .map(|trait_ref| trait_ref.trait_def)
            .find(|trait_def| {
                self.hir.definitions().name(*trait_def) == name
                    && self.is_core_partial_eq(*trait_def)
            })
    }

    /// Resolves the call an equality operator makes, when the type has one.
    ///
    /// `None` keeps the structural comparison, which is the whole rule for a
    /// scalar, a `*str`, a `*[T]`, an array, a tuple, or an aggregate without an
    /// implementation.
    pub(super) fn equality_call(
        &mut self,
        expr: HirExprId,
        op: BinaryOp,
        ty: TyId,
        span: Span,
    ) -> Option<EqualityCall> {
        // The compiler compares these types itself, and the standard library's
        // implementation for each one mirrors that comparison. Dispatching would
        // also make the implementation's own `*self == *other` recurse.
        if self.uses_compiler_comparison(ty) {
            return None;
        }
        let trait_def = self.equality_implementation(ty)?;
        let eq_name = self.interner.intern(EQ);
        let mut candidates = self.protocol_candidates(ty, trait_def, eq_name, false);
        if candidates.len() != 1 {
            return None;
        }
        let candidate = candidates.pop()?;
        let (candidate, negate) = if op == BinaryOp::Ne {
            match self.with_protocol_method(&candidate, self.interner.intern(NE)) {
                Some(with_ne) => (with_ne, false),
                // The implementation inherits `ne` from the trait, so the
                // operator calls `eq` and negates its answer.
                None => (candidate, true),
            }
        } else {
            (candidate, false)
        };
        let call = self.build_protocol_call(&candidate, ty, span)?;
        if !self.call_is_equality(ty, &call.method) {
            return None;
        }
        let recorded = EqualityCall { call, negate };
        self.record_equality(expr, recorded.clone());
        Some(recorded)
    }

    /// Returns `true` when the compiler owns the comparison of `ty`.
    ///
    /// A scalar compares by value and a `*str` by its bytes; both comparisons are
    /// part of the language, so the operator never turns them into a call. Every
    /// other type reaches the operator through its implementation, if it has
    /// one.
    fn uses_compiler_comparison(&self, ty: TyId) -> bool {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Bool
            | TyKind::Char
            | TyKind::Int(_)
            | TyKind::Uint(_)
            | TyKind::Float(_)
            | TyKind::Unit
            | TyKind::Never => true,
            TyKind::Ref { pointee, .. } => {
                matches!(self.hir.ty_ctxt().kind(pointee), TyKind::Str)
            }
            _ => false,
        }
    }

    /// Returns `true` when `method` compares two shared views of `ty` into a
    /// `bool`.
    ///
    /// The trait declares that signature and every implementation is checked
    /// against it, so a mismatch is a broken invariant rather than a program
    /// error. Answering `false` keeps the operator total instead of lowering a
    /// call the rest of the pipeline cannot use.
    fn call_is_equality(&mut self, ty: TyId, method: &crate::results::ResolvedMethod) -> bool {
        if method.receiver_adjust != ReceiverAdjust::SharedBorrow
            || method.arg_tys.len() != 1
            || !method.receiver_chain.is_empty()
        {
            return false;
        }
        let other = self.hir.ty_ctxt().ref_ty_with(RefKind::Shared, ty);
        let argument = self.resolve_deep(method.arg_tys[0]);
        let expected = self.resolve_deep(other);
        let returned = self.resolve_deep(method.ret_ty);
        argument == expected && self.is_bool(returned)
    }

    /// Returns `true` when `trait_def` is the standard library's `PartialEq`.
    ///
    /// The operator depends on one trait, and a package may declare a trait with
    /// the same name. The `core` package is reserved by the compiler, so its
    /// `PartialEq` is the only declaration the operator accepts, and an
    /// unrelated trait in a user package never changes what `==` does.
    fn is_core_partial_eq(&self, trait_def: DefId) -> bool {
        let module = self.hir.module_of_def(trait_def);
        let package = self.hir.package(self.hir.module(module).package);
        self.interner.resolve(package.name) == "core"
    }

    /// Reports `op` when `ty` cannot be compared, and returns whether it can.
    pub(super) fn check_comparable(&self, op: &str, ty: TyId, span: Span) -> bool {
        match self.comparability(ty) {
            Ok(()) => true,
            Err(reason) => {
                self.report_not_comparable(op, ty, reason, span);
                false
            }
        }
    }

    /// Returns whether `ty` supports `==` and `!=`.
    fn comparability(&self, ty: TyId) -> Result<(), NotComparable> {
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            // `Error` is already diagnosed, and an unresolved variable cannot be
            // judged yet; treating both as comparable keeps one mistake from
            // cascading into unrelated equality errors.
            TyKind::Bool
            | TyKind::Char
            | TyKind::Int(_)
            | TyKind::Uint(_)
            | TyKind::Float(_)
            | TyKind::Unit
            | TyKind::Never
            | TyKind::Error
            | TyKind::Infer(_) => Ok(()),
            TyKind::Ref { pointee, .. } => match tcx.kind(pointee) {
                TyKind::Str => Ok(()),
                TyKind::Slice { element } => self.comparability(element),
                TyKind::Dyn { .. } => Err(NotComparable::TraitObject),
                _ => Err(NotComparable::ThinReference),
            },
            // Raw pointers compare addresses, which is exactly their equality
            // contract; the metadata does not participate.
            TyKind::RawPtr { .. } => Ok(()),
            TyKind::Array { element, .. } => self.comparability(element),
            TyKind::Tuple(tuple) => {
                for element in tcx.tuple_elements(tuple) {
                    self.comparability_field(element)?;
                }
                Ok(())
            }
            TyKind::Adt { adt, args, .. } => {
                let definition = tcx.adt(adt);
                match definition.kind {
                    AdtKind::Struct => {
                        for field in &definition.fields {
                            self.comparability_field(tcx.substitute(field.ty, args))?;
                        }
                    }
                    AdtKind::Enum => {
                        for variant in &definition.variants {
                            for field in &variant.fields {
                                self.comparability_field(tcx.substitute(field.ty, args))?;
                            }
                        }
                    }
                    // A closure has no equality operation of its own; type
                    // checking rejects the comparison before code generation.
                    AdtKind::Closure => return Err(NotComparable::Value(ty)),
                    // Comparing a union by bytes would read the inactive field,
                    // and there is no tag that selects a field set to compare.
                    AdtKind::Union => return Err(NotComparable::Union),
                }
                Ok(())
            }
            TyKind::FnPtr(_) => Err(NotComparable::FunctionPointer),
            TyKind::Param(_) => Err(NotComparable::Parameter),
            // The declaration does not say which type the comparison would read,
            // so equality is only available after normalization.
            TyKind::Projection { .. } => Err(NotComparable::Projection),
            // An unsized value cannot be an operand, so these only appear while
            // recovering from another error.
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Opaque { .. }
            | TyKind::FnSig(_) => Err(NotComparable::Value(ty)),
        }
    }

    /// Requires a nested value to be comparable, naming it in the reason.
    fn comparability_field(&self, field: TyId) -> Result<(), NotComparable> {
        self.comparability(field)
            .map_err(|_| NotComparable::Value(field))
    }

    fn report_not_comparable(&self, op: &str, ty: TyId, reason: NotComparable, span: Span) {
        let help = match reason {
            NotComparable::ThinReference => {
                "a reference compares its address, not its pointee; compare the value or its fields"
            }
            NotComparable::TraitObject => {
                "a trait object erases the concrete type, so its values have no equality; compare a concrete value"
            }
            NotComparable::Parameter => {
                "a type parameter has no equality; compare a value of a concrete type"
            }
            NotComparable::Projection => {
                "an associated type has no equality before its implementation is known; compare a value of a concrete type"
            }
            NotComparable::FunctionPointer => {
                "a function pointer has no `==`; compare the result of calling it, or store an explicit tag"
            }
            NotComparable::Union => {
                "a union has no tag, so there is no active field to compare; compare a field, or store an explicit tag beside the union"
            }
            NotComparable::Value(culprit) => {
                let name = self.ty_text(culprit);
                self.error(
                    seal_error_codes::E3002,
                    span,
                    format!(
                        "operator `{op}` cannot be applied to type `{}`",
                        self.ty_text(ty)
                    ),
                )
                .help(format!(
                    "the value of type `{name}` inside it has no equality"
                ))
                .emit();
                return;
            }
        };
        self.error(
            seal_error_codes::E3002,
            span,
            format!(
                "operator `{op}` cannot be applied to type `{}`",
                self.ty_text(ty)
            ),
        )
        .help(help)
        .emit();
    }
}
