//! Iteration over the stored elements in ascending order.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

/// A non-allocating iterator over shared element views in ascending order.
///
/// The iterator copies its cursor, so [`Iter::peek`] answers without moving
/// the iterator and [`Clone`] produces an independent cursor.
public struct Iter<T> {
  pairs: btreemap::Iter<T, ()>,
}

/// An owning iterator over a set's elements in ascending order.
///
/// The tree keeps the allocation alive; every element is moved out as the
/// iterator reaches it, and the remaining elements drop with the set.
public struct IntoIter<T, A> {
  pairs: btreemap::IntoIter<T, (), A>,
}

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Returns an iterator over shared element views in ascending order.
  public func iter(self: *BTreeSet<T, A>) -> Iter<T> {
    Iter { pairs: (*self).map.iter() }
  }

  /// Consumes the set and returns an iterator over its elements in ascending
  /// order.
  public func into_iter(self: BTreeSet<T, A>) -> IntoIter<T, A> {
    IntoIter { pairs: self.map.into_iter() }
  }
}

impl<T> Clone for Iter<T> {
  func clone(self: *Iter<T>) -> Iter<T> {
    Iter { pairs: (*self).pairs.clone() }
  }
}

impl<T> Iter<T> {
  /// Returns a shared view of the next element without moving the cursor.
  public func peek(self: *Iter<T>) -> Option<*T> {
    (*self).pairs.peek_key()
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

impl<T: Ord, A: Allocator + Clone> Iterator for IntoIter<T, A> {
  type Item = T;

  func has_next(self: *IntoIter<T, A>) -> bool {
    (*self).pairs.has_next()
  }

  func next(self: *mut IntoIter<T, A>) -> T {
    let pair = (*self).pairs.next();
    pair.0
  }
}
