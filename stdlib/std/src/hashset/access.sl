//! Membership tests that do not modify the set.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Reports whether `value` is present.
  public func contains(self: *HashSet<T, S, A>, value: *T) -> bool {
    (*self).map.contains_key(value)
  }

  /// Returns a shared view of the stored element that equals `value`.
  ///
  /// The view names the element inside the set, not the argument, so a caller
  /// reads the value the set holds. A missing element returns `Option::None`.
  public func get(self: *HashSet<T, S, A>, value: *T) -> Option<*T> {
    match (*self).map.get_key_value(value) {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }
}
