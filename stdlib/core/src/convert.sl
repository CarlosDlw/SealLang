//! Value, reference, and view conversions.
//!
//! The traits here sit at the centre of the conversion vocabulary:
//!
//! - [`From`] and [`Into`] move or build a value of another type.
//! - [`AsRef`] and [`AsMut`] lend a cheap shared or exclusive view without
//!   transferring ownership.
//!
//! `Into` has one blanket implementation over `From`, so an implementation of
//! `From` supplies both directions of the conversion. A type never implements
//! `Into` directly for a conversion that `From` can express.

module convert;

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
