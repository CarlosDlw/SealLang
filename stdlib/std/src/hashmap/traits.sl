//! Standard conversions and indexed access.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::default::Default;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

impl<K: Eq + Hash, V, S: BuildHasher + Default, A: Allocator + Clone + Default> Default
  for HashMap<K, V, S, A>
{
  func default() -> HashMap<K, V, S, A> {
    HashMap::with_hasher_in(S::default(), A::default())
  }
}

/// Reads the value stored under a key.
///
/// Brackets follow the same rule as a vector: a missing key stops the run with a
/// message instead of returning a value, because the expression must read as a
/// value. A caller that expects a missing key calls [`HashMap::get`].
impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> Index<*K> for HashMap<K, V, S, A> {
  type Output = V;

  func index(self: *HashMap<K, V, S, A>, key: *K) -> *V {
    match self.get(key) {
      Option::Some(value) => value,
      Option::None => panic("HashMap key is not present"),
    }
  }
}

/// Writes the value stored under a key, or stops the run when it is missing.
impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> IndexMut<*K> for HashMap<K, V, S, A> {
  func index_mut(self: *mut HashMap<K, V, S, A>, key: *K) -> *mut V {
    match self.get_mut(key) {
      Option::Some(value) => value,
      Option::None => panic("HashMap key is not present"),
    }
  }
}
