//! An ordered set backed by a B-tree.
//!
//! The set keeps its elements in a [`BTreeMap`] whose value is `()`, so every
//! tree invariant is stated once: sorted keys, node capacities, splits, merges,
//! and the free lists that reuse entry and node storage. A membership test is
//! one map lookup, and iteration visits the elements in ascending order.
//!
//! ```seal
//! use std::btreeset::BTreeSet;
//!
//! let mut tags = BTreeSet::<*str>::new();
//! assert(tags.insert("native"));
//! assert(!tags.insert("native"));
//! assert(tags.contains(&"native"));
//! assert_eq(*tags.first().unwrap(), "native");
//! ```
//!
//! An element must implement `Ord`. Insertion, lookup, and removal compare
//! elements by that order, and iteration visits them in ascending order.

module btreeset;

use alloc::Allocator;
use alloc::Global;
use core::clone::Clone;
use core::cmp::Ord;
use btreemap::BTreeMap;

/// A set of unique elements ordered by `Ord`.
///
/// `A` is the allocator and defaults to the global heap, so `BTreeSet<T>` names
/// a set over `Global`. The set keeps its own copy of the allocator, so a
/// temporary list such as the one used by [`BTreeSet::retain`] uses the same
/// backend as the tree.
public struct BTreeSet<T, A = Global> {
  map: BTreeMap<T, (), A>,
  allocator: A,
}

impl<T: Ord> BTreeSet<T, Global> {
  /// Creates an empty set on the global heap.
  public func new() -> BTreeSet<T, Global> {
    BTreeSet::new_in(Global {})
  }

  /// Creates an empty set with storage reserved for `capacity` elements.
  public func with_capacity(capacity: usize) -> BTreeSet<T, Global> {
    BTreeSet::with_capacity_in(capacity, Global {})
  }
}

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Creates an empty set through `allocator`.
  public func new_in(allocator: A) -> BTreeSet<T, A> {
    BTreeSet {
      map: BTreeMap::<T, (), A>::new_in(allocator.clone()),
      allocator: allocator,
    }
  }

  /// Creates an empty set with storage reserved for `capacity` elements.
  ///
  /// The hint reserves the map's entry arena directly and reserves enough
  /// nodes for at least half-full leaves. It never changes the set's
  /// observable shape.
  public func with_capacity_in(capacity: usize, allocator: A) -> BTreeSet<T, A> {
    BTreeSet {
      map: BTreeMap::<T, (), A>::with_capacity_in(capacity, allocator.clone()),
      allocator: allocator,
    }
  }

  /// Returns the number of stored elements.
  public func len(self: *BTreeSet<T, A>) -> usize {
    (*self).map.len()
  }

  /// Reports whether the set holds no element.
  public func is_empty(self: *BTreeSet<T, A>) -> bool {
    (*self).map.is_empty()
  }

  /// Removes every element and keeps the arenas' allocations.
  public func clear(self: *mut BTreeSet<T, A>) {
    (*self).map.clear()
  }
}
