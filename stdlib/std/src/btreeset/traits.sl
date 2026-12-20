//! Standard conversions.

module btreeset;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use core::default::Default;

impl<T: Ord, A: Allocator + Clone + Default> Default for BTreeSet<T, A> {
  /// Creates an empty set from the default allocator.
  func default() -> BTreeSet<T, A> {
    BTreeSet::new_in(A::default())
  }
}
