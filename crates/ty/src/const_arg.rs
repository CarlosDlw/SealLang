//! Scalar constant arguments and mixed generic substitutions.
//!
//! A const generic argument is a value, not a type. The semantic layer keeps it
//! in [`ConstArg`] and places type and const arguments in one ordered list
//! through [`GenericArg`], matching declaration order.

use crate::id::{ConstInferId, ConstParamId, TyId};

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
