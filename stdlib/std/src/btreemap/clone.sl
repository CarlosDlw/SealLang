//! Duplication of a whole map.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;

impl<K: Ord + Clone, V: Clone, A: Allocator + Clone> Clone for BTreeMap<K, V, A> {
  /// Returns an independent map with cloned keys and values.
  ///
  /// The copy reserves the original length and inserts every pair in ascending
  /// order through the ordinary path, so its nodes obey the same bounds and
  /// split rule as the original.
  func clone(self: *BTreeMap<K, V, A>) -> BTreeMap<K, V, A> {
    let mut copy = BTreeMap::<K, V, A>::with_capacity_in(
      (*self).len,
      (*self).allocator.clone(),
    );
    let mut iterator = (*self).iter();
    while iterator.has_next() {
      let pair = iterator.next();
      let key = (*pair.0).clone();
      let value = (*pair.1).clone();
      let _ = copy.insert(key, value);
    }
    copy
  }
}
