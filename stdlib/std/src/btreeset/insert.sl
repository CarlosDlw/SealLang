//! Insertion and replacement.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Adds `value` and reports whether it was absent.
  ///
  /// A value that is already present leaves the set unchanged: the stored
  /// element keeps its tree position and the argument is dropped. A new
  /// element enters its leaf, and every full node on the way back to the root
  /// splits around its median element.
  public func insert(self: *mut BTreeSet<T, A>, value: T) -> bool {
    (*self).map.insert(value, ()).is_none()
  }

  /// Adds `value` and returns the stored element it replaced.
  ///
  /// The replaced element leaves its position first, so the new element takes
  /// the same position and the tree neither grows nor allocates. A value that
  /// is absent is inserted and `Option::None` is returned.
  public func replace(self: *mut BTreeSet<T, A>, value: T) -> Option<T> {
    let stored = (*self).map.remove_entry(&value);
    let _ = (*self).map.insert(value, ());
    match stored {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }
}
