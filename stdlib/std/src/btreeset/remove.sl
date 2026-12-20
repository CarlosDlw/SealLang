//! Removal, extraction, and retention.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;
use vec::Vec;

impl<T: Ord, A: Allocator + Clone> BTreeSet<T, A> {
  /// Removes `value` and reports whether it was present.
  ///
  /// The tree rebalances from the affected leaf up to the root, borrowing from
  /// a sibling or merging with it when a node falls below its minimum.
  public func remove(self: *mut BTreeSet<T, A>, value: *T) -> bool {
    (*self).map.remove_entry(value).is_some()
  }

  /// Removes `value` and returns the stored element.
  ///
  /// `remove` reports presence and drops the element; `take` hands the stored
  /// element back, so a caller can read the exact value the set owned.
  public func take(self: *mut BTreeSet<T, A>, value: *T) -> Option<T> {
    match (*self).map.remove_entry(value) {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Removes and returns the smallest stored element.
  public func pop_first(self: *mut BTreeSet<T, A>) -> Option<T> {
    match (*self).map.pop_first() {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Removes and returns the largest stored element.
  public func pop_last(self: *mut BTreeSet<T, A>) -> Option<T> {
    match (*self).map.pop_last() {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Keeps the elements for which `keep` returns `true`.
  ///
  /// Every element leaves the tree in descending order, the predicate reads a
  /// shared view of its element, and accepted elements are inserted back in
  /// ascending order. Rejected elements are dropped. The temporary list uses
  /// the set's allocator and is released before the call returns.
  ///
  /// # Panics
  ///
  /// Panics when the temporary list cannot be allocated.
  public func retain<F: FnMut(*T) -> bool>(self: *mut BTreeSet<T, A>, keep: F) {
    let mut keep = keep;
    let mut elements = Vec::<T, A>::with_capacity_in(
      (*self).len(),
      (*self).allocator.clone(),
    );
    while (*self).len() > 0 {
      match (*self).pop_last() {
        Option::Some(element) => elements.push(element),
        Option::None => {},
      }
    }
    while elements.len() > 0 {
      match elements.pop() {
        Option::Some(element) => {
          if keep(&element) {
            let _ = (*self).insert(element);
          }
        }
        Option::None => {},
      }
    }
  }
}
