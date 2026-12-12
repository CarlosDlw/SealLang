//! Equality and ordering for `bool` and `char`.

module cmp;

use option::Option;

impl PartialEq for bool {
  func eq(self: *bool, other: *bool) -> bool {
    *self == *other
  }
}

impl Eq for bool {}

impl PartialOrd for bool {
  func partial_cmp(self: *bool, other: *bool) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for bool {
  /// `false` sorts before `true`.
  func cmp(self: *bool, other: *bool) -> Ordering {
    match *self {
      false => match *other {
        false => Ordering::Equal,
        true => Ordering::Less,
      },
      true => match *other {
        false => Ordering::Greater,
        true => Ordering::Equal,
      },
    }
  }
}

impl PartialEq for char {
  func eq(self: *char, other: *char) -> bool {
    *self == *other
  }
}

impl Eq for char {}

impl PartialOrd for char {
  func partial_cmp(self: *char, other: *char) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for char {
  /// Orders two scalars by their code point.
  func cmp(self: *char, other: *char) -> Ordering {
    let left = (*self).to_u32();
    let right = (*other).to_u32();
    if left < right {
      Ordering::Less
    } else if left > right {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}
