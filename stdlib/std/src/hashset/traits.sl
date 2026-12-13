//! Standard conversions.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::default::Default;
use core::hash::BuildHasher;
use core::hash::Hash;
use hashmap::HashMap;

impl<T: Eq + Hash, S: BuildHasher + Default, A: Allocator + Clone + Default> Default
  for HashSet<T, S, A>
{
  /// Creates an empty set from the default factory and allocator.
  func default() -> HashSet<T, S, A> {
    let allocator = A::default();
    HashSet {
      map: HashMap::<T, (), S, A>::with_hasher_in(S::default(), allocator.clone()),
      allocator: allocator,
    }
  }
}
