//! Scalar constant arguments and mixed generic substitutions.
//!
//! A const generic argument is a value, not a type. The semantic layer keeps it
//! in [`ConstArg`] and places type and const arguments in one ordered list
//! through [`GenericArg`], matching declaration order.

use seal_def::DefId;

use crate::id::{ConstInferId, ConstParamId, SubstsId, TyId};

/// A canonical scalar value carried by a const generic argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConstScalar {
    /// A `bool` value.
    Bool(bool),
    /// A `char` value.
    Char(char),
    /// An integer value truncated to the declared integer type's width.
    Int(u128),
}

/// A type-level constant argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConstArg {
    /// A declared const parameter.
    Param(ConstParamId),
    /// A fully evaluated scalar value together with its scalar type.
    Value {
        /// The scalar type of the argument.
        ty: TyId,
        /// The canonical scalar value.
        value: ConstScalar,
    },
    /// A written const expression whose value is not yet known.
    ///
    /// `def` names the anonymous const body and `args` holds the generic
    /// arguments visible where the expression was written. A closed expression
    /// evaluates during normalization; a symbolic one keeps its arguments and is
    /// evaluated again after monomorphization substitutes them.
    Unevaluated {
        /// The anonymous const expression definition.
        def: DefId,
        /// The generic arguments visible at the expression site.
        args: SubstsId,
    },
    /// A written `_` placeholder that the checker turns into an inference
    /// variable.
    Hole {
        /// The expected scalar type of the argument.
        ty: TyId,
    },
    /// A const inference variable.
    Infer(ConstInferId),
    /// A failed const argument that already produced a diagnostic.
    Error,
}

impl ConstArg {
    /// Creates an integer value argument of the given integer type.
    pub fn int(ty: TyId, bits: u128) -> Self {
        Self::Value {
            ty,
            value: ConstScalar::Int(bits),
        }
    }

    /// Returns the unsigned integer value, when this is a concrete integer.
    pub fn as_u64(self) -> Option<u64> {
        match self {
            Self::Value {
                value: ConstScalar::Int(bits),
                ..
            } => u64::try_from(bits).ok(),
            _ => None,
        }
    }

    /// Returns the scalar value, when this argument is concrete.
    pub fn scalar(self) -> Option<ConstScalar> {
        match self {
            Self::Value { value, .. } => Some(value),
            _ => None,
        }
    }
}

/// The answer a const-evaluation query gives during normalization.
///
/// The query layer lives above the type checker and the type context. Lower
/// layers see only this closed vocabulary, so a normalization failure is a
/// typed answer instead of a missing value or a silent zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstEvalOutcome {
    /// The expression evaluated to a concrete typed scalar.
    Value(ConstArg),
    /// The expression still depends on unresolved parameters.
    Symbolic,
    /// Evaluation failed and already reported its diagnostic.
    Error,
    /// The evaluator hit an internal invariant failure.
    Internal(String),
}

/// Evaluates an anonymous const expression.
///
/// The type checker and other lower layers call this trait without depending on
/// the query service or constant evaluator crates.
pub trait ConstEvaluator {
    /// Evaluates `def` with the generic arguments `args`.
    ///
    /// A closed expression in `args` must answer with a concrete value or a
    /// diagnosed failure. A symbolic expression answers [`ConstEvalOutcome::Symbolic`]
    /// and is evaluated again after its parameters are substituted.
    fn evaluate_const(&self, def: DefId, args: SubstsId) -> ConstEvalOutcome;
}

/// One positional generic argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenericArg {
    /// A type argument.
    Type(TyId),
    /// A const value argument.
    Const(ConstArg),
}

impl GenericArg {
    /// Returns the type, when this is a type argument.
    pub fn ty(self) -> Option<TyId> {
        match self {
            Self::Type(ty) => Some(ty),
            Self::Const(_) => None,
        }
    }

    /// Returns the type or an error type when a type was expected.
    pub fn expect_ty(self, error: TyId) -> TyId {
        match self {
            Self::Type(ty) => ty,
            Self::Const(_) => error,
        }
    }
}
