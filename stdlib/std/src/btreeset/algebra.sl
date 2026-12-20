//! Membership between whole sets, the four ordered set operations, moving,
//! and splitting.
//!
//! Every operation walks the two ascending sequences with a merge cursor, so
//! it compares each element at most once per step. `has_next` copies the
//! cursor and scans the copy, so it answers without consuming an element, and
//! `next` walks the real cursor to the same result.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use core::cmp::Ordering;
use option::Option;

/// An iterator over the elements of one set that the other omits, in ascending
/// order.
public struct Difference<T> {
  left: btreemap::Iter<T, ()>,
  right: btreemap::Iter<T, ()>,
}

/// An iterator over the elements both sets hold, in ascending order.
public struct Intersection<T> {
  left: btreemap::Iter<T, ()>,
  right: btreemap::Iter<T, ()>,
}

/// An iterator over the elements of both sets without repeats, in ascending
/// order.
public struct Union<T> {
  left: btreemap::Iter<T, ()>,
  right: btreemap::Iter<T, ()>,
}

/// An iterator over the elements that exactly one set holds, in ascending
/// order.
public struct SymmetricDifference<T> {
  left: btreemap::Iter<T, ()>,
  right: btreemap::Iter<T, ()>,
}

/// Compares the next elements of two cursors without moving either one.
func peek_ordering<T: Ord>(
  left: *btreemap::Iter<T, ()>,
  right: *btreemap::Iter<T, ()>,
) -> Option<Ordering> {
  match (left.peek_key(), right.peek_key()) {
    (Option::Some(first), Option::Some(second)) => Option::Some(first.cmp(second)),
    _ => Option::None,
  }
}

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Reports whether the two sets share no element.
  public func is_disjoint(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> bool {
    let mut left = (*self).iter();
    let mut right = (*other).iter();
    while left.has_next() && right.has_next() {
      match peek_ordering(&left.pairs, &right.pairs) {
        Option::Some(Ordering::Less) => {
          let _ = left.next();
        }
        Option::Some(Ordering::Greater) => {
          let _ = right.next();
        }
        Option::Some(Ordering::Equal) => {
          return false;
        }
        Option::None => {
          return true;
        }
      }
    }
    true
  }

  /// Reports whether every element of this set is in `other`.
  ///
  /// A set that is larger than `other` cannot be a subset, so the sizes are
  /// compared before any walk.
  public func is_subset(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> bool {
    if (*self).len() > (*other).len() {
      return false;
    }
    let mut left = (*self).iter();
    let mut right = (*other).iter();
    while left.has_next() {
      if !right.has_next() {
        return false;
      }
      match peek_ordering(&left.pairs, &right.pairs) {
        Option::Some(Ordering::Less) => {
          return false;
        }
        Option::Some(Ordering::Greater) => {
          let _ = right.next();
        }
        Option::Some(Ordering::Equal) => {
          let _ = left.next();
          let _ = right.next();
        }
        Option::None => {
          return false;
        }
      }
    }
    true
  }

  /// Reports whether every element of `other` is in this set.
  public func is_superset(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> bool {
    (*other).is_subset(self)
  }

  /// Returns an iterator over the elements of this set that `other` omits.
  public func difference(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> Difference<T> {
    Difference {
      left: (*self).map.iter(),
      right: (*other).map.iter(),
    }
  }

  /// Returns an iterator over the elements both sets hold.
  public func intersection(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> Intersection<T> {
    Intersection {
      left: (*self).map.iter(),
      right: (*other).map.iter(),
    }
  }

  /// Returns an iterator over the elements of both sets without repeats.
  public func union(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> Union<T> {
    Union {
      left: (*self).map.iter(),
      right: (*other).map.iter(),
    }
  }

  /// Returns an iterator over the elements that exactly one set holds.
  public func symmetric_difference(
    self: *BTreeSet<T, A>,
    other: *BTreeSet<T, A>,
  ) -> SymmetricDifference<T> {
    SymmetricDifference {
      left: (*self).map.iter(),
      right: (*other).map.iter(),
    }
  }

  /// Moves every element from `other` into this set, leaving `other` empty.
  ///
  /// Elements already present in this set are kept, and an element from
  /// `other` that compares equal to one of them is dropped.
  public func append(self: *mut BTreeSet<T, A>, other: *mut BTreeSet<T, A>) {
    (*self).map.append(&mut (*other).map);
  }

  /// Splits the set at `value` and returns every element not less than
  /// `value`.
  ///
  /// The original set keeps the elements below `value`; the returned set gets
  /// the rest with the same allocator.
  public func split_off(
    self: *mut BTreeSet<T, A>,
    value: *T,
  ) -> BTreeSet<T, A> {
    BTreeSet {
      map: (*self).map.split_off(value),
      allocator: (*self).allocator.clone(),
    }
  }
}

impl<T: Ord> Iterator for Difference<T> {
  type Item = *T;

  func has_next(self: *Difference<T>) -> bool {
    let mut left = (*self).left.clone();
    let mut right = (*self).right.clone();
    while left.has_next() {
      if !right.has_next() {
        return true;
      }
      match peek_ordering(&left, &right) {
        Option::Some(Ordering::Less) => {
          return true;
        }
        Option::Some(Ordering::Equal) => {
          let _ = left.next();
          let _ = right.next();
        }
        Option::Some(Ordering::Greater) => {
          let _ = right.next();
        }
        Option::None => {
          return false;
        }
      }
    }
    false
  }

  func next(self: *mut Difference<T>) -> *T {
    while (*self).left.has_next() {
      if !(*self).right.has_next() {
        let pair = (*self).left.next();
        return pair.0;
      }
      match peek_ordering(&(*self).left, &(*self).right) {
        Option::Some(Ordering::Less) => {
          let pair = (*self).left.next();
          return pair.0;
        }
        Option::Some(Ordering::Greater) => {
          let _ = (*self).right.next();
        }
        Option::Some(Ordering::Equal) => {
          let _ = (*self).left.next();
          let _ = (*self).right.next();
        }
        Option::None => {}
      }
    }
    panic("Difference iterator is exhausted")
  }
}

impl<T: Ord> Iterator for Intersection<T> {
  type Item = *T;

  func has_next(self: *Intersection<T>) -> bool {
    let mut left = (*self).left.clone();
    let mut right = (*self).right.clone();
    while left.has_next() && right.has_next() {
      match peek_ordering(&left, &right) {
        Option::Some(Ordering::Less) => {
          let _ = left.next();
        }
        Option::Some(Ordering::Greater) => {
          let _ = right.next();
        }
        Option::Some(Ordering::Equal) => {
          return true;
        }
        Option::None => {
          return false;
        }
      }
    }
    false
  }

  func next(self: *mut Intersection<T>) -> *T {
    while (*self).left.has_next() && (*self).right.has_next() {
      match peek_ordering(&(*self).left, &(*self).right) {
        Option::Some(Ordering::Less) => {
          let _ = (*self).left.next();
        }
        Option::Some(Ordering::Greater) => {
          let _ = (*self).right.next();
        }
        Option::Some(Ordering::Equal) => {
          let pair = (*self).left.next();
          let _ = (*self).right.next();
          return pair.0;
        }
        Option::None => {}
      }
    }
    panic("Intersection iterator is exhausted")
  }
}

impl<T: Ord> Iterator for Union<T> {
  type Item = *T;

  func has_next(self: *Union<T>) -> bool {
    (*self).left.has_next() || (*self).right.has_next()
  }

  func next(self: *mut Union<T>) -> *T {
    if !(*self).left.has_next() && !(*self).right.has_next() {
      panic("Union iterator is exhausted")
    }
    match peek_ordering(&(*self).left, &(*self).right) {
      Option::Some(Ordering::Less) => {
        let pair = (*self).left.next();
        pair.0
      }
      Option::Some(Ordering::Greater) => {
        let pair = (*self).right.next();
        pair.0
      }
      Option::Some(Ordering::Equal) => {
        let pair = (*self).left.next();
        let _ = (*self).right.next();
        pair.0
      }
      Option::None => {
        if (*self).left.has_next() {
          let pair = (*self).left.next();
          pair.0
        } else {
          let pair = (*self).right.next();
          pair.0
        }
      }
    }
  }
}

impl<T: Ord> Iterator for SymmetricDifference<T> {
  type Item = *T;

  func has_next(self: *SymmetricDifference<T>) -> bool {
    let mut left = (*self).left.clone();
    let mut right = (*self).right.clone();
    while left.has_next() || right.has_next() {
      if left.has_next() && right.has_next() {
        match peek_ordering(&left, &right) {
          Option::Some(Ordering::Equal) => {
            let _ = left.next();
            let _ = right.next();
          }
          Option::Some(Ordering::Less) => {
            return true;
          }
          Option::Some(Ordering::Greater) => {
            return true;
          }
          Option::None => {
            return true;
          }
        }
      } else {
        return true;
      }
    }
    false
  }

  func next(self: *mut SymmetricDifference<T>) -> *T {
    while (*self).left.has_next() || (*self).right.has_next() {
      if (*self).left.has_next() && (*self).right.has_next() {
        match peek_ordering(&(*self).left, &(*self).right) {
          Option::Some(Ordering::Less) => {
            let pair = (*self).left.next();
            return pair.0;
          }
          Option::Some(Ordering::Greater) => {
            let pair = (*self).right.next();
            return pair.0;
          }
          Option::Some(Ordering::Equal) => {
            let _ = (*self).left.next();
            let _ = (*self).right.next();
          }
          Option::None => {}
        }
      } else if (*self).left.has_next() {
        let pair = (*self).left.next();
        return pair.0;
      } else {
        let pair = (*self).right.next();
        return pair.0;
      }
    }
    panic("SymmetricDifference iterator is exhausted")
  }
}
