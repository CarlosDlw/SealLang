//! Iteration over the stored elements.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;

/// A non-allocating iterator over shared element views.
///
/// The order is the slot order of the underlying table, which is insertion
/// order until a removal frees a slot and a later insertion reuses it. A set is
/// unordered, so a caller sorts the elements when it needs a stable sequence.
public struct Iter<T> {
  pairs: hashmap::Iter<T, ()>,
}

/// An owning iterator over a set's elements.
///
/// The set keeps the allocation alive; every element is moved out as the
/// iterator reaches it, and the empty slots are dropped with the set.
public struct IntoIter<T, S, A> {
  pairs: hashmap::IntoIter<T, (), S, A>,
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Returns an iterator over shared element views.
  public func iter(self: *HashSet<T, S, A>) -> Iter<T> {
    Iter { pairs: (*self).map.iter() }
  }

  /// Consumes the set and returns an iterator over its elements.
  public func into_iter(self: HashSet<T, S, A>) -> IntoIter<T, S, A> {
    IntoIter { pairs: self.map.into_iter() }
  }
}

impl<T> Iterator for Iter<T> {
  type Item = *T;

  func has_next(self: *Iter<T>) -> bool {
    (*self).pairs.has_next()
  }

  func next(self: *mut Iter<T>) -> *T {
    let pair = (*self).pairs.next();
    pair.0
  }
}

impl<T, S, A: Allocator> Iterator for IntoIter<T, S, A> {
  type Item = T;

  func has_next(self: *IntoIter<T, S, A>) -> bool {
    (*self).pairs.has_next()
  }

  func next(self: *mut IntoIter<T, S, A>) -> T {
    let pair = (*self).pairs.next();
    pair.0
  }
}
