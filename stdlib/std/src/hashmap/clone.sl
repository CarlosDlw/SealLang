//! Duplication of a whole table.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;

impl<K: Eq + Hash + Clone, V: Clone, S: BuildHasher + Clone, A: Allocator + Clone> Clone
  for HashMap<K, V, S, A>
{
  /// Returns an independent table with cloned keys, values, and factory.
  ///
  /// The copy allocates its own buckets and slots and inserts every pair
  /// through the ordinary path, so its layout follows the same load factor as
  /// the original. The pairs are visited in slot order.
  func clone(self: *HashMap<K, V, S, A>) -> HashMap<K, V, S, A> {
    let mut copy = HashMap::<K, V, S, A>::with_capacity_and_hasher_in(
      (*self).len,
      (*self).build.clone(),
      (*self).allocator.clone(),
    );
    let mut iterator = (*self).iter();
    while iterator.has_next() {
      let pair = iterator.next();
      let key = (*pair.0).clone();
      let value = (*pair.1).clone();
      copy.insert(key, value);
    }
    copy
  }
}
