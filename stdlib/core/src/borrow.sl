//! Key-preserving borrowing.
//!
//! A borrowed view is useful beyond an ordinary reference conversion when the
//! borrowed form and the owner form behave as the same key: equality and hashing
//! must agree. Hash tables use this contract to look up an owned key through a
//! lighter borrowed view.

module borrow;

/// A value that can be borrowed as another type with equivalent key behavior.
///
/// The returned reference is tied to the borrow of `self`. When `Self` and `T`
/// are used as keys, their equality and hash behavior must agree: borrowing a
/// value must not change which key it represents.
///
/// `T` may be unsized, so a growable container can lend an owned string as
/// `str` or a vector as a slice. Use [`core::convert::AsRef`] when only the
/// view matters and the key contract does not apply.
public trait Borrow<'a, T: ?Sized> {
  /// Borrows `self` as a reference to `T`.
  func borrow(self: *'a Self) -> *'a T;
}
