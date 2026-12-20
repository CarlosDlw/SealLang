//! Filtering, moving another map, and splitting.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use core::cmp::Ordering;
use option::Option;
use vec::Vec;

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Keeps the pairs for which `keep` returns `true`.
  ///
  /// Every pair leaves the tree in ascending order, the predicate reads a
  /// shared view of its key and value, and accepted pairs are inserted back.
  /// Rejected pairs are dropped. The temporary list uses the map's allocator
  /// and is released before the call returns.
  ///
  /// # Panics
  ///
  /// Panics when the temporary list cannot be allocated.
  public func retain<F: FnMut(*K, *V) -> bool>(
    self: *mut BTreeMap<K, V, A>,
    keep: F,
  ) {
    let mut keep = keep;
    let mut pairs = Vec::<(K, V), A>::with_capacity_in(
      (*self).len,
      (*self).allocator.clone(),
    );
    while (*self).len > 0 {
      match (*self).pop_first() {
        Option::Some(pair) => pairs.push(pair),
        Option::None => {},
      }
    }
    while pairs.len() > 0 {
      match pairs.pop() {
        Option::Some(pair) => {
          let key = pair.0;
          let value = pair.1;
          if keep(&key, &value) {
            let _ = (*self).insert(key, value);
          }
        }
        Option::None => {},
      }
    }
  }

  /// Moves every pair from `other` into this map, leaving `other` empty.
  ///
  /// The pairs are removed from `other` in ascending order and inserted here,
  /// so keys already present keep the value from `other`.
  public func append(self: *mut BTreeMap<K, V, A>, other: *mut BTreeMap<K, V, A>) {
    while (*other).len > 0 {
      match (*other).pop_first() {
        Option::Some(pair) => {
          let _ = (*self).insert(pair.0, pair.1);
        }
        Option::None => {},
      }
    }
  }

  /// Splits the map at `key` and returns every pair whose key is not less than
  /// `key`.
  ///
  /// The original map keeps the keys below `key`; the returned map gets the
  /// rest with the same allocator. Comparing the largest key first lets the
  /// split stop as soon as it reaches the boundary.
  public func split_off(
    self: *mut BTreeMap<K, V, A>,
    key: *K,
  ) -> BTreeMap<K, V, A> {
    let mut split = BTreeMap::<K, V, A>::new_in((*self).allocator.clone());
    while (*self).len > 0 {
      let index = self.last_entry_index();
      if index == NO_INDEX {
        return split;
      }
      let entry = self.entry_at(index);
      match (*entry).key.cmp(key) {
        Ordering::Less => {
          return split;
        }
        Ordering::Greater => {}
        Ordering::Equal => {}
      }
      match (*self).pop_last() {
        Option::Some(pair) => {
          let _ = split.insert(pair.0, pair.1);
        }
        Option::None => {
          return split;
        }
      }
    }
    split
  }
}
