//! Duplication of a whole set.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;

impl<T: Eq + Hash + Clone, S: BuildHasher + Clone, A: Allocator + Clone> Clone
  for HashSet<T, S, A>
{
  /// Returns an independent set with cloned elements and factory.
  ///
  /// The copy allocates its own buckets and slots and inserts every cloned
  /// element through the ordinary path, so its layout follows the same load
  /// factor as the original.
  func clone(self: *HashSet<T, S, A>) -> HashSet<T, S, A> {
    HashSet {
      map: (*self).map.clone(),
      allocator: (*self).allocator.clone(),
    }
  }
}
