//! A hash table from key to value.
//!
//! The table keeps the pairs in one vector and the bucket chains in another, so
//! a lookup touches one integer per bucket and then the stored pairs. A chain
//! links the pairs that share a bucket through their index, and an empty bucket
//! stores zero, which is why every stored index is written as the index plus one.
//!
//! The load factor is three quarters: once the table holds that share, the
//! bucket vector doubles and every stored pair moves to its new chain. A removed
//! pair leaves its slot empty and its index goes to a free list, so a later
//! insertion reuses the hole before the slot vector grows.
//!
//! ```seal
//! use std::hashmap::HashMap;
//!
//! let mut ages = HashMap::<*str, u32>::new();
//! ages.insert("ada", 36u32);
//! assert(ages.get(&"ada").unwrap() == &36u32);
//! assert(!ages.contains_key(&"grace"));
//! ```
//!
//! A key must be `Eq` and `Hash`, and the two must agree: two equal keys hash the
//! same. [`DefaultBuildHasher`] supplies SipHash-1-3, and a different factory or
//! allocator is a type argument.

module hashmap;

use alloc::Allocator;
use alloc::Global;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::DefaultBuildHasher;
use core::hash::Hash;
use option::Option;
use vec::Vec;

/// One stored pair and the links that keep its bucket chain.
///
/// `next` is the following index plus one, so zero means the chain ends. `hash`
/// is stored, so a rehash of the table and a removal never recompute it, and a
/// lookup compares the hash before it compares the key.
struct Slot<K, V> {
  hash: u64,
  next: usize,
  key: K,
  value: V,
}

/// A hash table from key to value.
///
/// `S` is the hasher factory and `A` the allocator. Both have defaults, so
/// `HashMap<K, V>` names a map over the standard hasher and the global heap.
public struct HashMap<K, V, S = DefaultBuildHasher, A = Global> {
  build: S,
  allocator: A,
  buckets: Vec<usize, A>,
  slots: Vec<Option<Slot<K, V>>, A>,
  free: Vec<usize, A>,
  len: usize,
  occupied: usize,
}

/// Returns the bucket `hash` selects in a table with `count` buckets.
func bucket_of(hash: u64, count: usize) -> usize {
  (hash % (count as u64)) as usize
}

/// Returns the bucket count that holds `pairs` pairs under the load factor.
///
/// The result is a power of two and at least eight, and it leaves a quarter of
/// the buckets empty so an insertion rarely walks a full chain.
func buckets_for(pairs: usize) -> usize {
  let mut count = 8usize;
  while pairs > count - count / 4 {
    count = count * 2;
  }
  count
}

impl<K: Eq + Hash, V> HashMap<K, V, DefaultBuildHasher, Global> {
  /// Creates an empty map over the standard hasher and the global heap.
  public func new() -> HashMap<K, V, DefaultBuildHasher, Global> {
    HashMap::with_hasher_in(DefaultBuildHasher {}, Global {})
  }

  /// Creates an empty map with room for `capacity` pairs.
  public func with_capacity(capacity: usize) -> HashMap<K, V, DefaultBuildHasher, Global> {
    HashMap::with_capacity_and_hasher_in(capacity, DefaultBuildHasher {}, Global {})
  }
}

impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> HashMap<K, V, S, A> {
  /// Creates an empty map with `build` as its hasher factory.
  public func with_hasher_in(build: S, allocator: A) -> HashMap<K, V, S, A> {
    HashMap {
      build: build,
      allocator: allocator.clone(),
      buckets: Vec::<usize, A>::new_in(allocator.clone()),
      slots: Vec::<Option<Slot<K, V>>, A>::new_in(allocator.clone()),
      free: Vec::<usize, A>::new_in(allocator),
      len: 0usize,
      occupied: 0usize,
    }
  }

  /// Creates an empty map with room for `capacity` pairs.
  public func with_capacity_and_hasher_in(
    capacity: usize,
    build: S,
    allocator: A,
  ) -> HashMap<K, V, S, A> {
    let count = if capacity == 0 {
      0usize
    } else {
      buckets_for(capacity)
    };
    let mut buckets = Vec::<usize, A>::with_capacity_in(count, allocator.clone());
    buckets.resize(count, 0usize);
    HashMap {
      build: build,
      allocator: allocator.clone(),
      buckets: buckets,
      slots: Vec::<Option<Slot<K, V>>, A>::with_capacity_in(capacity, allocator.clone()),
      free: Vec::<usize, A>::new_in(allocator),
      len: 0usize,
      occupied: 0usize,
    }
  }

  /// Returns the number of stored pairs.
  public func len(self: *HashMap<K, V, S, A>) -> usize {
    (*self).len
  }

  /// Reports whether the map holds no pair.
  public func is_empty(self: *HashMap<K, V, S, A>) -> bool {
    (*self).len == 0
  }

  /// Returns how many pairs the map holds before its buckets grow.
  public func capacity(self: *HashMap<K, V, S, A>) -> usize {
    let count = (*self).buckets.len();
    count - count / 4
  }

  /// Removes every pair and keeps the allocation.
  public func clear(self: *mut HashMap<K, V, S, A>) {
    (*self).slots.clear();
    (*self).free.clear();
    let mut index = 0usize;
    while index < (*self).buckets.len() {
      (*self).buckets[index] = 0usize;
      index += 1;
    }
    (*self).len = 0usize;
    (*self).occupied = 0usize;
  }

  /// Returns the hash of `key` under this map's factory.
  func hash_key(self: *HashMap<K, V, S, A>, key: *K) -> u64 {
    let mut hasher = (*self).build.build_hasher();
    (*key).hash(&mut hasher);
    hasher.finish()
  }

  /// Returns the slot that holds `key`, or `Option::None`.
  ///
  /// The chain is walked from the bucket head. A pair is compared only when its
  /// stored hash matches, so a different hash costs one integer comparison.
  func find_index(self: *HashMap<K, V, S, A>, key: *K) -> Option<usize> {
    let count = (*self).buckets.len();
    if count == 0 {
      return Option::None;
    }
    let hash = self.hash_key(key);
    let mut cursor = (*self).buckets[bucket_of(hash, count)];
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
        return Option::Some(index);
      }
      cursor = (*slot).next;
    }
    Option::None
  }
}
