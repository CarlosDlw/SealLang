//! Duplication that keeps the original usable.
//!
//! `Copy` duplicates a value by bits, and only a type the compiler accepts as
//! copyable may use it. `Clone` is the explicit contract: a type states how to
//! produce an independent equal value, and a caller that clones decides to pay
//! for it. The two do not imply each other here, so a type with owned storage
//! (a vector, a map, a box) can be cloned while staying movable.
//!
//! ```seal
//! use core::clone::Clone;
//!
//! let mut values = Vec::<i32>::new();
//! values.push(1);
//! let copy = values.clone();
//! values.push(2);
//! assert(copy.len() == 1);
//! assert(values.len() == 2);
//! ```
//!
//! The scalar and text types clone by value, `Option` and `Result` clone their
//! elements, and `Ordering` clones by its variant.

module clone;

/// A type whose values can be duplicated.
///
/// An implementation returns an independent value: changing one copy must not
/// change the other. A clone of a container clones its elements, so the element
/// type must be `Clone` too.
public trait Clone {
  /// Returns an independent copy of `self`.
  func clone(self: *Self) -> Self;
}
