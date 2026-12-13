//! A hash table of unique elements.
//!
//! The set keeps its elements in a [`HashMap`] whose value is `()`, so every
//! invariant of the table is stated once: the bucket chains, the slot vector,
//! the free list, and the three-quarter load factor. A membership test is one
//! map lookup, and an insertion is a map insertion that reports whether the
//! element was already present.
//!
//! ```seal
//! use std::hashset::HashSet;
//!
//! let mut tags = HashSet::<*str>::new();
//! assert(tags.insert("native"));
//! assert(!tags.insert("native"));
//! assert(tags.contains(&"native"));
//! ```
//!
//! An element must be `Eq` and `Hash`, and the two must agree: two equal
//! elements hash the same. [`DefaultBuildHasher`] supplies SipHash-1-3, and a
//! different factory or allocator is a type argument.

module hashset;

use alloc::Allocator;
use alloc::Global;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::DefaultBuildHasher;
use core::hash::Hash;
use hashmap::HashMap;

/// A set of unique elements.
///
/// `S` is the hasher factory and `A` the allocator. Both have defaults, so
/// `HashSet<T>` names a set over the standard hasher and the global heap.
///
/// The set keeps its own copy of the allocator, so an operation that needs
/// temporary storage, such as [`HashSet::retain`], uses the same backend as the
/// table.
public struct HashSet<T, S = DefaultBuildHasher, A = Global> {
  map: HashMap<T, (), S, A>,
  allocator: A,
}

impl<T: Eq + Hash> HashSet<T, DefaultBuildHasher, Global> {
  /// Creates an empty set over the standard hasher and the global heap.
  public func new() -> HashSet<T, DefaultBuildHasher, Global> {
    HashSet::with_hasher_in(DefaultBuildHasher {}, Global {})
  }

  /// Creates an empty set with room for `capacity` elements.
  public func with_capacity(capacity: usize) -> HashSet<T, DefaultBuildHasher, Global> {
    HashSet::with_capacity_and_hasher_in(capacity, DefaultBuildHasher {}, Global {})
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Creates an empty set with `build` as its hasher factory and `allocator` as
  /// its heap.
  public func with_hasher_in(build: S, allocator: A) -> HashSet<T, S, A> {
    HashSet {
      map: HashMap::<T, (), S, A>::with_hasher_in(build, allocator.clone()),
      allocator: allocator,
    }
  }

  /// Creates an empty set with room for `capacity` elements.
  public func with_capacity_and_hasher_in(
    capacity: usize,
    build: S,
    allocator: A,
  ) -> HashSet<T, S, A> {
    HashSet {
      map: HashMap::<T, (), S, A>::with_capacity_and_hasher_in(
        capacity,
        build,
        allocator.clone(),
      ),
      allocator: allocator,
    }
  }

  /// Returns the number of stored elements.
  public func len(self: *HashSet<T, S, A>) -> usize {
    (*self).map.len()
  }

  /// Reports whether the set holds no element.
  public func is_empty(self: *HashSet<T, S, A>) -> bool {
    (*self).map.is_empty()
  }

  /// Returns how many elements the set holds before its buckets grow.
  public func capacity(self: *HashSet<T, S, A>) -> usize {
    (*self).map.capacity()
  }

  /// Removes every element and keeps the allocation.
  public func clear(self: *mut HashSet<T, S, A>) {
    (*self).map.clear()
  }
}
