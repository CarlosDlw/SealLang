//! Iteration over the stored pairs.

module hashmap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;

/// A non-allocating iterator over shared pair views.
///
/// The order is the slot order, which is insertion order until a removal frees a
/// slot and a later insertion reuses it. A map is unordered, so a caller sorts
/// the pairs when it needs a stable sequence.
public struct Iter<K, V> {
  slots: *[Option<Slot<K, V>>],
  index: usize,
}

/// A non-allocating iterator over exclusive value views.
public struct IterMut<K, V> {
  slots: *mut [Option<Slot<K, V>>],
  index: usize,
}

/// An owning iterator over a map's pairs.
///
/// The map keeps the allocation alive; every pair is moved out as the iterator
/// reaches it, and the empty slots are dropped with the map.
public struct IntoIter<K, V, S, A> {
  map: HashMap<K, V, S, A>,
}

impl<K: Eq + Hash, V, S: BuildHasher, A: Allocator + Clone> HashMap<K, V, S, A> {
  /// Returns an iterator over shared key and value views.
  public func iter(self: *HashMap<K, V, S, A>) -> Iter<K, V> {
    Iter {
      slots: (*self).slots.as_slice(),
      index: 0usize,
    }
  }

  /// Returns an iterator over shared key and exclusive value views.
  public func iter_mut(self: *mut HashMap<K, V, S, A>) -> IterMut<K, V> {
    IterMut {
      slots: (*self).slots.as_mut_slice(),
      index: 0usize,
    }
  }

  /// Consumes the map and returns an iterator over its pairs.
  public func into_iter(self: HashMap<K, V, S, A>) -> IntoIter<K, V, S, A> {
    IntoIter { map: self }
  }
}

impl<K, V> Clone for Iter<K, V> {
  /// Returns a copy of the cursor over the same allocation.
  ///
  /// Both copies visit the pairs the other has not reached, so a caller can
  /// probe ahead without moving the original cursor.
  func clone(self: *Iter<K, V>) -> Iter<K, V> {
    Iter {
      slots: (*self).slots,
      index: (*self).index,
    }
  }
}

impl<K, V> Iterator for Iter<K, V> {
  type Item = (*K, *V);

  func has_next(self: *Iter<K, V>) -> bool {
    let mut index = (*self).index;
    while index < (*self).slots.len() {
      let entry = &(*self).slots[index];
      match entry {
        Option::Some(_) => {
          return true;
        },
        Option::None => {},
      }
      index += 1;
    }
    false
  }

  func next(self: *mut Iter<K, V>) -> (*K, *V) {
    while (*self).index < (*self).slots.len() {
      let index = (*self).index;
      (*self).index = index + 1;
      let entry = &(*self).slots[index];
      match entry {
        Option::Some(slot) => {
          return (&(*slot).key, &(*slot).value);
        },
        Option::None => {},
      }
    }
    panic("HashMap iterator is exhausted")
  }
}

impl<K, V> Iterator for IterMut<K, V> {
  type Item = (*K, *mut V);

  func has_next(self: *IterMut<K, V>) -> bool {
    let mut index = (*self).index;
    while index < (*self).slots.len() {
      let entry = &(*self).slots[index];
      match entry {
        Option::Some(_) => {
          return true;
        },
        Option::None => {},
      }
      index += 1;
    }
    false
  }

  func next(self: *mut IterMut<K, V>) -> (*K, *mut V) {
    while (*self).index < (*self).slots.len() {
      let index = (*self).index;
      (*self).index = index + 1;
      let entry = &mut (*self).slots[index];
      match entry {
        Option::Some(slot) => {
          return (&(*slot).key, &mut (*slot).value);
        },
        Option::None => {},
      }
    }
    panic("HashMap iterator is exhausted")
  }
}

impl<K, V, S, A: Allocator> Iterator for IntoIter<K, V, S, A> {
  type Item = (K, V);

  func has_next(self: *IntoIter<K, V, S, A>) -> bool {
    (*self).map.len > 0
  }

  func next(self: *mut IntoIter<K, V, S, A>) -> (K, V) {
    while (*self).map.slots.len() > 0 {
      match (*self).map.slots.pop() {
        Option::Some(entry) => match entry {
          Option::Some(slot) => {
            (*self).map.len = (*self).map.len - 1;
            return (slot.key, slot.value);
          },
          Option::None => {},
        },
        Option::None => {},
      }
    }
    panic("HashMap iterator is exhausted")
  }
}
