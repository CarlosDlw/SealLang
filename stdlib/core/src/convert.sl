//! Value, reference, and view conversions.
//!
//! The traits here sit at the centre of the conversion vocabulary:
//!
//! - [`From`] and [`Into`] move or build a value of another type infallibly.
//! - [`TryFrom`] and [`TryInto`] return a typed error when a value cannot be
//!   represented by the destination type.
//! - [`AsRef`] and [`AsMut`] lend a cheap shared or exclusive view without
//!   transferring ownership.
//!
//! `Into` has one blanket implementation over `From`, and `TryInto` has one
//! blanket implementation over `TryFrom`. A `From` implementation also supplies
//! `TryFrom` with [`Infallible`] as the error type. A type never implements
//! `Into` or `TryInto` directly for a conversion its corresponding `From` or
//! `TryFrom` implementation can express.

module convert;

use clone::Clone;
use cmp::Eq;
use cmp::PartialEq;
use fmt::Developer;
use fmt::Error as FmtError;
use fmt::Format;
use fmt::Formatter;
use fmt::Human;
use result::Result;

/// A type that can be built from a value of another type.
///
/// Implementations must be infallible and preserve the meaning of the input.
/// Use a fallible result type when the conversion can reject a value.
public trait From<T> {
  /// Converts `value` into `Self`.
  func from(value: T) -> Self;
}

/// Conversion into a value of another type.
///
/// This trait is implemented automatically for every `From` implementation.
/// Write `From<T> for Self` and call `.into()` or `T::from(value)` instead of
/// implementing both traits.
public trait Into<T> {
  /// Converts `self` into `T`.
  func into(self: Self) -> T;
}

impl<T> From<T> for T {
  /// Returns the same value unchanged.
  func from(value: T) -> T {
    value
  }
}

impl<T, U: From<T>> Into<U> for T {
  /// Delegates to the destination type's `From<T>` implementation.
  func into(self: T) -> U {
    U::from(self)
  }
}

/// A type that can be built from a value of another type, or reject it.
///
/// Implementations either return the converted value or an error that explains
/// why the input has no representation in `Self`. A conversion that is total
/// must use [`From`] instead, which automatically supplies `TryFrom` with
/// [`Infallible`] as the error type.
public trait TryFrom<T> {
  /// Why a value could not be converted.
  type Error;

  /// Converts `value` into `Self`, or reports why it cannot be represented.
  func try_from(value: T) -> Result<Self, Self::Error>;
}

/// Fallible conversion into a value of another type.
///
/// This trait is implemented automatically for every `TryFrom` implementation.
/// Write `TryFrom<T> for Self` and call `.try_into()` instead of implementing
/// both traits.
public trait TryInto<T> {
  /// Why a value could not be converted.
  type Error;

  /// Converts `self` into `T`, or reports why it cannot be represented.
  func try_into(self: Self) -> Result<T, Self::Error>;
}

/// The error type of a conversion that cannot fail.
///
/// The enum has no variants, so no value of this type can be constructed. The
/// blanket `TryFrom` implementation over [`Into`] uses it as the associated
/// error type and always returns `Result::Ok`.
public enum Infallible {}

impl Copy for Infallible {}

impl Clone for Infallible {
  /// This method cannot be called because `Infallible` has no values.
  func clone(self: *Infallible) -> Infallible {
    match *self {}
  }
}

impl PartialEq for Infallible {
  /// This method cannot be called because `Infallible` has no values.
  func eq(self: *Infallible, other: *Infallible) -> bool {
    let _ = other;
    match *self {}
  }
}

impl Eq for Infallible {}

impl Format<Human> for Infallible {
  /// This method cannot be called because `Infallible` has no values.
  func fmt(self: *Infallible, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = f;
    match *self {}
  }
}

impl Format<Developer> for Infallible {
  /// This method cannot be called because `Infallible` has no values.
  func fmt(self: *Infallible, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = f;
    match *self {}
  }
}

impl<'a> error::Error<'a> for Infallible {}

impl<T, U: Into<T>> TryFrom<U> for T {
  type Error = Infallible;

  /// Converts through the infallible `Into` implementation.
  func try_from(value: U) -> Result<T, Infallible> {
    Result::Ok(value.into())
  }
}

impl<T, U: TryFrom<T>> TryInto<U> for T {
  type Error = U::Error;

  /// Delegates to the destination type's `TryFrom<T>` implementation.
  func try_into(self: T) -> Result<U, U::Error> {
    U::try_from(self)
  }
}

/// An integer value outside the destination type's range.
///
/// Returned by the range-checked primitive integer `TryFrom` implementations.
/// The fields are private and no public constructor exists, so a caller can
/// only observe the error, format it, or use it as an error value.
public struct TryFromIntError {
  private_marker: bool,
}

impl Copy for TryFromIntError {}

impl Clone for TryFromIntError {
  /// Returns the same range error.
  func clone(self: *TryFromIntError) -> TryFromIntError {
    TryFromIntError { private_marker: (*self).private_marker }
  }
}

impl PartialEq for TryFromIntError {
  /// Two range errors have the same meaning.
  func eq(self: *TryFromIntError, other: *TryFromIntError) -> bool {
    (*self).private_marker == (*other).private_marker
  }
}

impl Eq for TryFromIntError {}

impl TryFromIntError {
  /// Builds a range error for the primitive conversion implementations.
  internal const func new() -> TryFromIntError {
    TryFromIntError { private_marker: false }
  }
}

impl Format<Human> for TryFromIntError {
  func fmt(self: *TryFromIntError, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = self;
    f.text("value out of range for this integer type")
  }
}

impl Format<Developer> for TryFromIntError {
  func fmt(self: *TryFromIntError, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = self;
    f.text("TryFromIntError")
  }
}

impl<'a> error::Error<'a> for TryFromIntError {}

/// A code point that is not a Unicode scalar value.
///
/// Returned by `TryFrom<u32> for char` when the input is a surrogate or above
/// `U+10FFFF`. The fields are private and no public constructor exists.
public struct CharTryFromError {
  private_marker: bool,
}

impl Copy for CharTryFromError {}

impl Clone for CharTryFromError {
  /// Returns the same character range error.
  func clone(self: *CharTryFromError) -> CharTryFromError {
    CharTryFromError { private_marker: (*self).private_marker }
  }
}

impl PartialEq for CharTryFromError {
  /// Two character range errors have the same meaning.
  func eq(self: *CharTryFromError, other: *CharTryFromError) -> bool {
    (*self).private_marker == (*other).private_marker
  }
}

impl Eq for CharTryFromError {}

impl CharTryFromError {
  /// Builds a range error for the character conversion implementations.
  internal const func new() -> CharTryFromError {
    CharTryFromError { private_marker: false }
  }
}

impl Format<Human> for CharTryFromError {
  func fmt(self: *CharTryFromError, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = self;
    f.text("value is not a Unicode scalar value")
  }
}

impl Format<Developer> for CharTryFromError {
  func fmt(self: *CharTryFromError, f: *mut Formatter) -> Result<(), FmtError> {
    let _ = self;
    f.text("CharTryFromError")
  }
}

impl<'a> error::Error<'a> for CharTryFromError {}

/// Why a float value cannot be converted to an integer type.
///
/// `NotFinite` rejects NaN and both infinities. `Overflow` rejects a finite
/// value whose mathematical value lies outside the destination range, including
/// a negative fraction rejected by an unsigned destination.
public enum TryFromFloatError {
  /// The input is NaN or an infinity.
  NotFinite,
  /// The input is finite but outside the destination type's range.
  Overflow,
}

impl Copy for TryFromFloatError {}

impl Clone for TryFromFloatError {
  /// Returns the same float conversion error.
  func clone(self: *TryFromFloatError) -> TryFromFloatError {
    match *self {
      TryFromFloatError::NotFinite => TryFromFloatError::NotFinite,
      TryFromFloatError::Overflow => TryFromFloatError::Overflow,
    }
  }
}

impl PartialEq for TryFromFloatError {
  /// Two float conversion errors are equal when they have the same variant.
  func eq(self: *TryFromFloatError, other: *TryFromFloatError) -> bool {
    match (*self, *other) {
      (TryFromFloatError::NotFinite, TryFromFloatError::NotFinite) => true,
      (TryFromFloatError::Overflow, TryFromFloatError::Overflow) => true,
      (TryFromFloatError::NotFinite, TryFromFloatError::Overflow) => false,
      (TryFromFloatError::Overflow, TryFromFloatError::NotFinite) => false,
    }
  }
}

impl Eq for TryFromFloatError {}

impl Format<Human> for TryFromFloatError {
  func fmt(self: *TryFromFloatError, f: *mut Formatter) -> Result<(), FmtError> {
    match *self {
      TryFromFloatError::NotFinite => {
        f.text("cannot convert a non-finite float to an integer")
      }
      TryFromFloatError::Overflow => {
        f.text("float value out of range for this integer type")
      }
    }
  }
}

impl Format<Developer> for TryFromFloatError {
  func fmt(self: *TryFromFloatError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text(match *self {
      TryFromFloatError::NotFinite => "TryFromFloatError::NotFinite",
      TryFromFloatError::Overflow => "TryFromFloatError::Overflow",
    })
  }
}

impl<'a> error::Error<'a> for TryFromFloatError {}

/// A cheap shared view of a value as another type.
///
/// The returned reference borrows `self`; the value stays owned by the caller.
/// The conversion must not allocate or run user-visible work.
public trait AsRef<T: ?Sized> {
  /// Returns a shared view of `self` as `T`.
  func as_ref(self: *Self) -> *T;
}

/// A cheap exclusive view of a value as another type.
///
/// The returned reference borrows `self` exclusively. The conversion must not
/// allocate or run user-visible work, and it must preserve the owner's
/// invariants while the view is used.
public trait AsMut<T: ?Sized> {
  /// Returns an exclusive view of `self` as `T`.
  func as_mut(self: *mut Self) -> *mut T;
}
