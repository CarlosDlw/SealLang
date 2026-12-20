//! Duplication of a whole set.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;

impl<T: Ord + Clone, A: Allocator + Clone> Clone for BTreeSet<T, A> {
  /// Returns an independent set with cloned elements.
  ///
  /// The copy allocates its own tree and inserts every cloned element in
  /// ascending order through the ordinary path, so its nodes obey the same
  /// bounds and split rule as the original.
  func clone(self: *BTreeSet<T, A>) -> BTreeSet<T, A> {
    BTreeSet {
      map: (*self).map.clone(),
      allocator: (*self).allocator.clone(),
    }
  }
}
