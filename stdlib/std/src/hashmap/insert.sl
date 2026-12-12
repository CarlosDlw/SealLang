//! Insertion and growth.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;
use vec::Vec;

impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> HashMap<K, V, S, A> {
  /// Stores `value` under `key` and returns the value it replaced.
  ///
  /// A key already present keeps its slot, so its chain position does not move.
  /// A new key takes a free slot when one exists, and the table grows before the
  /// insertion that would pass the load factor.
  public func insert(self: *mut HashMap<K, V, S, A>, key: K, value: V) -> Option<V> {
    let hash = self.hash_key(&key);
    let count = (*self).buckets.len();
    if count == 0 || (*self).occupied + 1 > count - count / 4 {
      self.grow();
    }
    let count = (*self).buckets.len();
    let bucket = bucket_of(hash, count);
    let mut cursor = (*self).buckets[bucket];
    while cursor != 0 {
      let index = cursor - 1;
      let entry = match (*self).slots.get_mut(index) {
        Option::Some(entry) => entry,
        Option::None => {
          break;
        },
      };
      let slot = match entry {
        Option::Some(slot) => slot,
        Option::None => {
          break;
        },
      };
      if (*slot).hash == hash && (*slot).key.eq(&key) {
        let replaced = mem::replace(&mut (*slot).value, value);
        return Option::Some(replaced);
      }
      cursor = (*slot).next;
    }
    let index = self.take_slot();
    let head = (*self).buckets[bucket];
    (*self).buckets[bucket] = index + 1;
    match (*self).slots.get_mut(index) {
      Option::Some(entry) => {
        *entry = Option::Some(Slot {
          hash: hash,
          next: head,
          key: key,
          value: value,
        });
      },
      Option::None => panic("HashMap slot is missing"),
    }
    (*self).occupied = (*self).occupied + 1;
    (*self).len = (*self).len + 1;
    Option::None
  }

  /// Returns the index of a free slot, extending the slot vector when none is.
  func take_slot(self: *mut HashMap<K, V, S, A>) -> usize {
    match (*self).free.pop() {
      Option::Some(index) => index,
      Option::None => {
        (*self).slots.push(Option::None);
        (*self).slots.len() - 1
      },
    }
  }

  /// Doubles the bucket vector and moves every stored pair to its new chain.
  ///
  /// The slot vector and the free list do not change: only `next` and the bucket
  /// heads are rewritten, so a pair keeps its address and its free holes.
  func grow(self: *mut HashMap<K, V, S, A>) {
    let count = (*self).buckets.len();
    let next_count = if count == 0 {
      8usize
    } else {
      count * 2
    };
    let mut buckets = Vec::<usize, A>::with_capacity_in(next_count, (*self).allocator.clone());
    buckets.resize(next_count, 0usize);
    let mut index = 0usize;
    while index < (*self).slots.len() {
      let entry = match (*self).slots.get_mut(index) {
        Option::Some(entry) => entry,
        Option::None => {
          break;
        },
      };
      let slot = match entry {
        Option::Some(slot) => slot,
        Option::None => {
          index += 1;
          continue;
        },
      };
      let bucket = bucket_of((*slot).hash, next_count);
      (*slot).next = buckets[bucket];
      buckets[bucket] = index + 1;
      index += 1;
    }
    (*self).buckets = buckets;
  }
}
