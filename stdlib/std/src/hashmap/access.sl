//! Lookups that do not modify the table.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> HashMap<K, V, S, A> {
  /// Reports whether `key` is present.
  public func contains_key(self: *HashMap<K, V, S, A>, key: *K) -> bool {
    match self.find_index(key) {
      Option::Some(_) => true,
      Option::None => false,
    }
  }

  /// Returns a shared view of the value stored under `key`.
  public func get(self: *HashMap<K, V, S, A>, key: *K) -> Option<*V> {
    match self.find_index(key) {
      Option::Some(index) => match (*self).slots.get(index) {
        Option::Some(entry) => match entry {
          Option::Some(slot) => Option::Some(&(*slot).value),
          Option::None => Option::None,
        },
        Option::None => Option::None,
      },
      Option::None => Option::None,
    }
  }

  /// Returns an exclusive view of the value stored under `key`.
  public func get_mut(self: *mut HashMap<K, V, S, A>, key: *K) -> Option<*mut V> {
    match self.find_index(key) {
      Option::Some(index) => match (*self).slots.get_mut(index) {
        Option::Some(entry) => match entry {
          Option::Some(slot) => Option::Some(&mut (*slot).value),
          Option::None => Option::None,
        },
        Option::None => Option::None,
      },
      Option::None => Option::None,
    }
  }
}
