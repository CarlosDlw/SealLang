//! Removal.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> HashMap<K, V, S, A> {
  /// Removes `key` and returns the stored pair.
  ///
  /// The pair leaves its chain, its slot becomes empty, and the index joins the
  /// free list. The slot vector does not shrink, so the address of every other
  /// pair stays the same while the map is borrowed.
  public func remove_entry(self: *mut HashMap<K, V, S, A>, key: *K) -> Option<(K, V)> {
    let count = (*self).buckets.len();
    if count == 0 {
      return Option::None;
    }
    let hash = self.hash_key(key);
    let bucket = bucket_of(hash, count);
    let mut previous: Option<usize> = Option::None;
    let mut cursor = (*self).buckets[bucket];
    while cursor != 0 {
      let index = cursor - 1;
      let entry = match (*self).slots.get(index) {
        Option::Some(entry) => entry,
        Option::None => {
          return Option::None;
        },
      };
      let slot = match entry {
        Option::Some(slot) => slot,
        Option::None => {
          return Option::None;
        },
      };
      if (*slot).hash == hash && (*slot).key.eq(key) {
        let next = (*slot).next;
        match previous {
          Option::Some(before) => match (*self).slots.get_mut(before) {
            Option::Some(before_entry) => match before_entry {
              Option::Some(before_slot) => (*before_slot).next = next,
              Option::None => {},
            },
            Option::None => {},
          },
          Option::None => {
            (*self).buckets[bucket] = next;
          },
        }
        let removed = match (*self).slots.get_mut(index) {
          Option::Some(entry) => mem::replace(entry, Option::None),
          Option::None => Option::None,
        };
        (*self).free.push(index);
        (*self).occupied = (*self).occupied - 1;
        (*self).len = (*self).len - 1;
        return match removed {
          Option::Some(slot) => Option::Some((slot.key, slot.value)),
          Option::None => Option::None,
        };
      }
      previous = Option::Some(index);
      cursor = (*slot).next;
    }
    Option::None
  }

  /// Removes `key` and returns its value.
  ///
  /// The stored key is dropped, and the slot is freed exactly as
  /// [`HashMap::remove_entry`] frees it.
  public func remove(self: *mut HashMap<K, V, S, A>, key: *K) -> Option<V> {
    match self.remove_entry(key) {
      Option::Some(pair) => Option::Some(pair.1),
      Option::None => Option::None,
    }
  }
}
