//! Constants and operands.

use seal_symbol::Symbol;
use seal_ty::{ConstArg, ConstRef, Instance, TyId};

use crate::place::Place;

/// A literal value embedded in a body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Constant {
    /// An integer literal with the type selected by the checker.
    Int {
        /// The value, widened to `u128`.
        value: u128,
        /// The signed or unsigned integer type.
        ty: TyId,
    },
    /// A floating-point literal with the type selected by the checker.
    Float {
        /// The value.
        value: f64,
        /// `f32` or `f64`.
        ty: TyId,
    },
    /// A boolean literal.
    Bool(bool),
    /// A character literal.
    Char(char),
    /// A const generic parameter read as a scalar value.
    ConstParam {
        /// The parameter identity.
        param: seal_ty::ConstParamId,
        /// The declared scalar type of the value.
        ty: TyId,
    },
    /// A symbolic or unevaluated const argument carried in a body.
    ConstArg(ConstArg),
    /// A string literal; the symbol holds the unescaped contents.
    Str {
        /// The unescaped contents.
        value: Symbol,
        /// The `*str` type selected by the checker.
        ty: TyId,
    },
    /// A C string literal; the symbol holds the unescaped contents.
    CStr {
        /// The unescaped contents, without the terminator.
        value: Symbol,
        /// The `*raw u8` type selected by the checker.
        ty: TyId,
    },
    /// The address of a Seal function, converted to a C function pointer.
    ///
    /// `ty` is the raw pointer type the cast produced. The instance is fully
    /// instantiated, so code generation can emit a C-ABI trampoline around the
    /// exact function body.
    FunctionAddr {
        /// The function and its complete type arguments.
        instance: Instance,
        /// The raw C function pointer type.
        ty: TyId,
    },
    /// The address of a closure body with an empty environment.
    ///
    /// A closure without captures can be called through a function pointer. The
    /// instance names the lifted body and `ty` is always a Seal function
    /// pointer type; code generation emits a trampoline that builds the empty
    /// environment.
    ClosureFnPtr {
        /// The closure and its complete type arguments.
        instance: Instance,
        /// The Seal function pointer type of the coerced value.
        ty: TyId,
    },
    /// The unit value.
    Unit,
}

/// A value read by an operation.
#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Operand {
    /// Reads a place without taking ownership.
    ///
    /// The type is usually `Copy`. The one operation that reads a non-`Copy`
    /// place this way is equality, which compares the value without consuming
    /// it, so the owner stays responsible for dropping it exactly once.
    Copy(Place),
    /// Reads a place and moves ownership out of it.
    Move(Place),
    /// Uses a literal directly.
    Constant(Constant),
    /// Reads a constant item's value.
    ///
    /// The value is produced by constant evaluation, so this operand has no
    /// place and cannot be written or borrowed. The reference names the
    /// definition and its arguments, or the declaration and the trait that
    /// selects one: instantiating a body rewrites the arguments and leaves a
    /// declaration symbolic, and monomorphization turns what is left into the
    /// definition whose value is read.
    Const(ConstRef),
}

impl Operand {
    /// Returns the place this operand reads, if it reads one.
    #[inline]
    pub fn place(&self) -> Option<Place> {
        match self {
            Self::Copy(place) | Self::Move(place) => Some(place.clone()),
            Self::Constant(_) | Self::Const(_) => None,
        }
    }
}
