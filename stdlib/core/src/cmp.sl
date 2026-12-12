//! Equality and ordering as contracts.
//!
//! `==` and `<` work on a concrete type because the compiler reads their values
//! directly. Generic code cannot do that: `T == U` needs a bound that names the
//! operation. These traits are that bound.
//!
//! ```seal
//! func largest<T: Ord>(values: *[T]) -> Option<*T> {
//!   // `values[i].cmp(...)` is available because `T: Ord`
//! }
//! ```
//!
//! The split follows the values each contract can promise:
//!
//! - [`PartialEq`] states `eq`. [`Eq`] adds nothing and states that `eq` is
//!   reflexive, symmetric, and transitive, which a container needs to trust.
//! - [`PartialOrd`] states `partial_cmp`, which returns `Option::None` when the
//!   two values are not comparable. A float with `NaN` is the reason it exists.
//! - [`Ord`] states `cmp`, a total order. A sorted container requires it,
//!   because every pair must have an answer.
//!
//! An implementation must agree with the operators: `a.eq(b)` reads the same as
//! `a == b`, and `a.cmp(b)` reads the same as comparing `a` and `b` with `<`.

module cmp;

use option::Option;

/// The result of a comparison.
public enum Ordering {
  /// The left value sorts before the right one.
  Less,
  /// The two values are equal in the order.
  Equal,
  /// The left value sorts after the right one.
  Greater,
}

impl Copy for Ordering {}

impl Ordering {
  /// Returns true when this ordering is [`Ordering::Less`].
  public func is_lt(self: *Ordering) -> bool {
    match *self {
      Ordering::Less => true,
      Ordering::Equal => false,
      Ordering::Greater => false,
    }
  }

  /// Returns true when this ordering is [`Ordering::Equal`].
  public func is_eq(self: *Ordering) -> bool {
    match *self {
      Ordering::Less => false,
      Ordering::Equal => true,
      Ordering::Greater => false,
    }
  }

  /// Returns true when this ordering is [`Ordering::Greater`].
  public func is_gt(self: *Ordering) -> bool {
    match *self {
      Ordering::Less => false,
      Ordering::Equal => false,
      Ordering::Greater => true,
    }
  }

  /// Returns the ordering that sorts the other way.
  public func reverse(self: *Ordering) -> Ordering {
    match *self {
      Ordering::Less => Ordering::Greater,
      Ordering::Equal => Ordering::Equal,
      Ordering::Greater => Ordering::Less,
    }
  }

  /// Returns this ordering unless it is `Equal`, and `other` otherwise.
  ///
  /// This is how a two-key comparison states that the second key breaks a tie.
  public func then(self: *Ordering, other: Ordering) -> Ordering {
    match *self {
      Ordering::Equal => other,
      Ordering::Less => Ordering::Less,
      Ordering::Greater => Ordering::Greater,
    }
  }
}

/// Equality: whether two values of one type are the same value.
public trait PartialEq {
  /// Reports whether `self` and `other` are the same value.
  func eq(self: *Self, other: *Self) -> bool;

  /// Reports whether `self` and `other` differ. It is the negation of `eq`.
  func ne(self: *Self, other: *Self) -> bool {
    !self.eq(other)
  }
}

/// Equality that behaves like a mathematical equivalence.
///
/// The implementation promises `eq` is reflexive, symmetric, and transitive. A
/// container relies on it to find the value it stored, so a type whose equality
/// is not an equivalence implements only [`PartialEq`].
public trait Eq: PartialEq {}

/// Ordering of pairs that may have no answer.
public trait PartialOrd: PartialEq {
  /// Compares `self` with `other`, or returns `Option::None` when the two are
  /// not comparable.
  func partial_cmp(self: *Self, other: *Self) -> Option<Ordering>;

  /// Reports whether `self` sorts before `other`.
  func lt(self: *Self, other: *Self) -> bool {
    match self.partial_cmp(other) {
      Option::Some(ordering) => ordering.is_lt(),
      Option::None => false,
    }
  }

  /// Reports whether `self` sorts before or equal to `other`.
  func le(self: *Self, other: *Self) -> bool {
    match self.partial_cmp(other) {
      Option::Some(ordering) => !ordering.is_gt(),
      Option::None => false,
    }
  }

  /// Reports whether `self` sorts after `other`.
  func gt(self: *Self, other: *Self) -> bool {
    match self.partial_cmp(other) {
      Option::Some(ordering) => ordering.is_gt(),
      Option::None => false,
    }
  }

  /// Reports whether `self` sorts after or equal to `other`.
  func ge(self: *Self, other: *Self) -> bool {
    match self.partial_cmp(other) {
      Option::Some(ordering) => !ordering.is_lt(),
      Option::None => false,
    }
  }
}

/// A total order: every pair of values has an answer.
///
/// A sorted container requires this contract, because a search needs a
/// direction for every comparison. `f32` and `f64` implement only [`PartialOrd`]
/// because `NaN` has no place in an order.
public trait Ord: Eq + PartialOrd {
  /// Compares `self` with `other`.
  func cmp(self: *Self, other: *Self) -> Ordering;
}
