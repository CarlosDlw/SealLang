//! Membership tests and extreme-element access.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Reports whether `value` is present.
  public func contains(self: *BTreeSet<T, A>, value: *T) -> bool {
    (*self).map.contains_key(value)
  }

  /// Returns a shared view of the stored element that compares equal to
  /// `value`.
  ///
  /// The view names the element inside the set, not the argument, so a caller
  /// reads the value the set holds. A missing element returns `Option::None`.
  public func get(self: *BTreeSet<T, A>, value: *T) -> Option<*T> {
    match (*self).map.get_key_value(value) {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Returns a shared view of the smallest stored element.
  public func first(self: *BTreeSet<T, A>) -> Option<*T> {
    (*self).map.first_key()
  }

  /// Returns a shared view of the largest stored element.
  public func last(self: *BTreeSet<T, A>) -> Option<*T> {
    (*self).map.last_key()
  }
}
