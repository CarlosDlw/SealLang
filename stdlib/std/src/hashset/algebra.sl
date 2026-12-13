//! Membership between whole sets, and the four set operations.
//!
//! Each operation returns an iterator over shared element views. `has_next`
//! copies the cursor and scans the copy, so it answers without consuming an
//! element, and `next` walks the real cursor to the same element. A loop that
//! calls both walks every gap between two results twice, which keeps the whole
//! walk linear.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;

/// An iterator over the elements of one set that the other omits.
public struct Difference<T, S, A> {
  pairs: hashmap::Iter<T, ()>,
  other: *HashSet<T, S, A>,
}

/// An iterator over the elements both sets hold.
public struct Intersection<T, S, A> {
  pairs: hashmap::Iter<T, ()>,
  other: *HashSet<T, S, A>,
}

/// An iterator over the elements of both sets without repeats.
///
/// The elements of the set the iterator came from come first, each once, and
/// then the elements only `other` holds. The order inside each group is the slot
/// order of its table.
public struct Union<T, S, A> {
  first: hashmap::Iter<T, ()>,
  second: hashmap::Iter<T, ()>,
  own: *HashSet<T, S, A>,
  other: *HashSet<T, S, A>,
  second_phase: bool,
}

/// An iterator over the elements that exactly one set holds.
public struct SymmetricDifference<T, S, A> {
  first: hashmap::Iter<T, ()>,
  second: hashmap::Iter<T, ()>,
  own: *HashSet<T, S, A>,
  other: *HashSet<T, S, A>,
  second_phase: bool,
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Reports whether the two sets share no element.
  public func is_disjoint(self: *HashSet<T, S, A>, other: *HashSet<T, S, A>) -> bool {
    let mut pairs = (*self).map.iter();
    while pairs.has_next() {
      let pair = pairs.next();
      if other.contains(pair.0) {
        return false;
      }
    }
    true
  }

  /// Reports whether every element of this set is in `other`.
  ///
  /// A set that is larger than `other` cannot be a subset, so the sizes are
  /// compared before any lookup.
  public func is_subset(self: *HashSet<T, S, A>, other: *HashSet<T, S, A>) -> bool {
    if (*self).map.len() > (*other).map.len() {
      return false;
    }
    let mut pairs = (*self).map.iter();
    while pairs.has_next() {
      let pair = pairs.next();
      if !other.contains(pair.0) {
        return false;
      }
    }
    true
  }

  /// Reports whether every element of `other` is in this set.
  public func is_superset(self: *HashSet<T, S, A>, other: *HashSet<T, S, A>) -> bool {
    (*other).is_subset(self)
  }

  /// Returns an iterator over the elements of this set that `other` omits.
  public func difference(
    self: *HashSet<T, S, A>,
    other: *HashSet<T, S, A>,
  ) -> Difference<T, S, A> {
    Difference {
      pairs: (*self).map.iter(),
      other: other,
    }
  }

  /// Returns an iterator over the elements both sets hold.
  public func intersection(
    self: *HashSet<T, S, A>,
    other: *HashSet<T, S, A>,
  ) -> Intersection<T, S, A> {
    Intersection {
      pairs: (*self).map.iter(),
      other: other,
    }
  }

  /// Returns an iterator over the elements of both sets without repeats.
  public func union(self: *HashSet<T, S, A>, other: *HashSet<T, S, A>) -> Union<T, S, A> {
    Union {
      first: (*self).map.iter(),
      second: (*other).map.iter(),
      own: self,
      other: other,
      second_phase: false,
    }
  }

  /// Returns an iterator over the elements that exactly one set holds.
  public func symmetric_difference(
    self: *HashSet<T, S, A>,
    other: *HashSet<T, S, A>,
  ) -> SymmetricDifference<T, S, A> {
    SymmetricDifference {
      first: (*self).map.iter(),
      second: (*other).map.iter(),
      own: self,
      other: other,
      second_phase: false,
    }
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> Union<T, S, A> {
  /// Reports whether the second group holds an element the first set omits.
  func second_available(self: *Union<T, S, A>) -> bool {
    let mut probe = (*self).second.clone();
    while probe.has_next() {
      let pair = probe.next();
      if !(*self).own.contains(pair.0) {
        return true;
      }
    }
    false
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> SymmetricDifference<T, S, A> {
  /// Reports whether the second group holds an element the first set omits.
  func second_available(self: *SymmetricDifference<T, S, A>) -> bool {
    let mut probe = (*self).second.clone();
    while probe.has_next() {
      let pair = probe.next();
      if !(*self).own.contains(pair.0) {
        return true;
      }
    }
    false
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> Iterator for Difference<T, S, A> {
  type Item = *T;

  func has_next(self: *Difference<T, S, A>) -> bool {
    let mut probe = (*self).pairs.clone();
    while probe.has_next() {
      let pair = probe.next();
      if !(*self).other.contains(pair.0) {
        return true;
      }
    }
    false
  }

  func next(self: *mut Difference<T, S, A>) -> *T {
    while (*self).pairs.has_next() {
      let pair = (*self).pairs.next();
      if !(*self).other.contains(pair.0) {
        return pair.0;
      }
    }
    panic("Difference iterator is exhausted")
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> Iterator for Intersection<T, S, A> {
  type Item = *T;

  func has_next(self: *Intersection<T, S, A>) -> bool {
    let mut probe = (*self).pairs.clone();
    while probe.has_next() {
      let pair = probe.next();
      if (*self).other.contains(pair.0) {
        return true;
      }
    }
    false
  }

  func next(self: *mut Intersection<T, S, A>) -> *T {
    while (*self).pairs.has_next() {
      let pair = (*self).pairs.next();
      if (*self).other.contains(pair.0) {
        return pair.0;
      }
    }
    panic("Intersection iterator is exhausted")
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> Iterator for Union<T, S, A> {
  type Item = *T;

  func has_next(self: *Union<T, S, A>) -> bool {
    if !(*self).second_phase && (*self).first.has_next() {
      return true;
    }
    self.second_available()
  }

  func next(self: *mut Union<T, S, A>) -> *T {
    while !(*self).second_phase {
      if (*self).first.has_next() {
        let pair = (*self).first.next();
        return pair.0;
      }
      (*self).second_phase = true;
    }
    while (*self).second.has_next() {
      let pair = (*self).second.next();
      if !(*self).own.contains(pair.0) {
        return pair.0;
      }
    }
    panic("Union iterator is exhausted")
  }
}

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> Iterator for SymmetricDifference<T, S, A> {
  type Item = *T;

  func has_next(self: *SymmetricDifference<T, S, A>) -> bool {
    if !(*self).second_phase {
      let mut probe = (*self).first.clone();
      while probe.has_next() {
        let pair = probe.next();
        if !(*self).other.contains(pair.0) {
          return true;
        }
      }
    }
    self.second_available()
  }

  func next(self: *mut SymmetricDifference<T, S, A>) -> *T {
    while !(*self).second_phase {
      if (*self).first.has_next() {
        let pair = (*self).first.next();
        if !(*self).other.contains(pair.0) {
          return pair.0;
        }
      } else {
        (*self).second_phase = true;
      }
    }
    while (*self).second.has_next() {
      let pair = (*self).second.next();
      if !(*self).own.contains(pair.0) {
        return pair.0;
      }
    }
    panic("SymmetricDifference iterator is exhausted")
  }
}
