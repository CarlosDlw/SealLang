//! Removal and retention.

module hashset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Eq;
use core::hash::BuildHasher;
use core::hash::Hash;
use option::Option;
use vec::Vec;

impl<T: Eq + Hash, S: BuildHasher, A: Allocator + Clone> HashSet<T, S, A> {
  /// Removes `value` and reports whether it was present.
  ///
  /// The element leaves its chain, its slot becomes empty, and the index joins
  /// the free list. The slot vector does not shrink.
  public func remove(self: *mut HashSet<T, S, A>, value: *T) -> bool {
    match (*self).map.remove_entry(value) {
      Option::Some(_) => true,
      Option::None => false,
    }
  }

  /// Removes `value` and returns the stored element.
  ///
  /// `remove` reports presence and drops the element; `take` hands the stored
  /// element back, so a caller can read the exact value the set owned.
  public func take(self: *mut HashSet<T, S, A>, value: *T) -> Option<T> {
    match (*self).map.remove_entry(value) {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Keeps the elements for which `keep` returns `true`.
  ///
  /// The predicate receives a shared view of the current element. Every element
  /// it rejects is dropped. The walk records the address of each rejected
  /// element first, because the table cannot be changed while the walk borrows
  /// it; the removals then run in one pass over the recorded addresses.
  ///
  /// # Panics
  ///
  /// Panics when the temporary list of rejected elements cannot be allocated.
  /// The list is released before the call returns, and it uses the set's
  /// allocator.
  public func retain<F: FnMut(*T) -> bool>(self: *mut HashSet<T, S, A>, keep: F) {
    let mut keep = keep;
    let mut doomed: Vec<*raw T, A> = Vec::<*raw T, A>::new_in((*self).allocator.clone());
    let mut pairs = (*self).map.iter();
    while pairs.has_next() {
      let pair = pairs.next();
      if !keep(pair.0) {
        doomed.push(&*pair.0 as *raw T);
      }
    }

    let mut index = 0usize;
    while index < doomed.len() {
      // The table never moves a slot when it removes a pair and nothing is
      // inserted here, so every recorded address still names its element.
      let value: *T = unsafe { raw_view(doomed[index]) };
      let _ = (*self).map.remove_entry(value);
      index += 1;
    }
  }
}
