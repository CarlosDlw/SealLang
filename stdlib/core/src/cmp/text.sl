//! Equality and ordering for borrowed text.
//!
//! `*str` orders lexicographically by UTF-8 byte. Two strings that differ only
//! in the bytes of a scalar therefore compare by those bytes, which is the order
//! a sort of byte strings expects and the one `BTreeMap<*str, V>` needs. It is
//! not locale-aware collation.

module cmp;

use option::Option;

impl PartialEq for *str {
  func eq(self: **str, other: **str) -> bool {
    *self == *other
  }
}

impl Eq for *str {}

impl PartialOrd for *str {
  func partial_cmp(self: **str, other: **str) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for *str {
  func cmp(self: **str, other: **str) -> Ordering {
    let left = (*self).as_bytes();
    let right = (*other).as_bytes();
    let limit = if left.len() < right.len() {
      left.len()
    } else {
      right.len()
    };
    let mut index = 0usize;
    while index < limit {
      if left[index] < right[index] {
        return Ordering::Less;
      }
      if left[index] > right[index] {
        return Ordering::Greater;
      }
      index += 1;
    }
    if left.len() < right.len() {
      Ordering::Less
    } else if left.len() > right.len() {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}
