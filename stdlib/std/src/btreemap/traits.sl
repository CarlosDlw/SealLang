//! Standard conversions and indexed access.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use core::default::Default;
use option::Option;

impl<K: Ord, V, A: Allocator + Clone + Default> Default for BTreeMap<K, V, A> {
  /// Creates an empty map from the default allocator.
  func default() -> BTreeMap<K, V, A> {
    BTreeMap::new_in(A::default())
  }
}

/// Reads the value stored under a key.
///
/// Brackets follow the same rule as the other standard containers: a missing
/// key stops the run with a message instead of returning a value. A caller
/// that expects a missing key calls [`BTreeMap::get`].
impl<K: Ord, V, A: Allocator + Clone> Index<*K> for BTreeMap<K, V, A> {
  type Output = V;

  func index(self: *BTreeMap<K, V, A>, key: *K) -> *V {
    match self.get(key) {
      Option::Some(value) => value,
      Option::None => panic("BTreeMap key is not present"),
    }
  }
}

/// Writes the value stored under a key, or stops the run when it is missing.
impl<K: Ord, V, A: Allocator + Clone> IndexMut<*K> for BTreeMap<K, V, A> {
  func index_mut(self: *mut BTreeMap<K, V, A>, key: *K) -> *mut V {
    match self.get_mut(key) {
      Option::Some(value) => value,
      Option::None => panic("BTreeMap key is not present"),
    }
  }
}
