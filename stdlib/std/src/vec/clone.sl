//! Duplication that owns its own storage.

module vec;

use alloc::Allocator;
use core::clone::Clone;
use option::Option;

impl<T: Clone, A: Allocator + Clone> Clone for Vec<T, A> {
  /// Returns a vector with an independent allocation and cloned elements.
  ///
  /// The copy reserves exactly the current length, so it never holds spare
  /// capacity it cannot use, and it keeps the same backend policy.
  func clone(self: *Vec<T, A>) -> Vec<T, A> {
    let mut copy = Vec::<T, A>::with_capacity_in((*self).length, (*self).allocator.clone());
    let mut index = 0usize;
    while index < (*self).length {
      match (*self).get(index) {
        Option::Some(value) => copy.push((*value).clone()),
        Option::None => {},
      }
      index += 1;
    }
    copy
  }
}
