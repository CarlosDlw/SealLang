//! Insertion and growth.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Adds `value` and reports whether it was absent.
  ///
  /// A value that is already present leaves the set unchanged, so the stored
  /// element keeps its slot and is not replaced. The table grows before the
  /// insertion that would pass the load factor.
  public func insert(self: *mut HashSet<T, S, A>, value: T) -> bool {
    (*self).map.insert(value, ()).is_none()
  }

  /// Adds `value` and returns the stored element it replaced.
  ///
  /// The replaced element leaves its slot first, so the new element takes the
  /// same slot and the table neither grows nor allocates. A value that is
  /// absent is inserted and `Option::None` is returned.
  public func replace(self: *mut HashSet<T, S, A>, value: T) -> Option<T> {
    let stored = (*self).map.remove_entry(&value);
    let _ = (*self).map.insert(value, ());
    match stored {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }
}
