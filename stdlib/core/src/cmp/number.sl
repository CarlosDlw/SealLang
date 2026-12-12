//! Equality and ordering for the numeric types.
//!
//! An integer is totally ordered: every pair has an answer, so it implements
//! `Ord`. A floating-point value is only partially ordered: `NaN` is comparable
//! with nothing, not even itself, so it implements `PartialEq` and
//! `PartialOrd` and never `Eq` or `Ord`.

module cmp;

use option::Option;

impl PartialEq for i8 {
  func eq(self: *i8, other: *i8) -> bool {
    *self == *other
  }
}

impl Eq for i8 {}

impl PartialOrd for i8 {
  func partial_cmp(self: *i8, other: *i8) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for i8 {
  func cmp(self: *i8, other: *i8) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for i16 {
  func eq(self: *i16, other: *i16) -> bool {
    *self == *other
  }
}

impl Eq for i16 {}

impl PartialOrd for i16 {
  func partial_cmp(self: *i16, other: *i16) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for i16 {
  func cmp(self: *i16, other: *i16) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for i32 {
  func eq(self: *i32, other: *i32) -> bool {
    *self == *other
  }
}

impl Eq for i32 {}

impl PartialOrd for i32 {
  func partial_cmp(self: *i32, other: *i32) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for i32 {
  func cmp(self: *i32, other: *i32) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for i64 {
  func eq(self: *i64, other: *i64) -> bool {
    *self == *other
  }
}

impl Eq for i64 {}

impl PartialOrd for i64 {
  func partial_cmp(self: *i64, other: *i64) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for i64 {
  func cmp(self: *i64, other: *i64) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for i128 {
  func eq(self: *i128, other: *i128) -> bool {
    *self == *other
  }
}

impl Eq for i128 {}

impl PartialOrd for i128 {
  func partial_cmp(self: *i128, other: *i128) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for i128 {
  func cmp(self: *i128, other: *i128) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for isize {
  func eq(self: *isize, other: *isize) -> bool {
    *self == *other
  }
}

impl Eq for isize {}

impl PartialOrd for isize {
  func partial_cmp(self: *isize, other: *isize) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for isize {
  func cmp(self: *isize, other: *isize) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for u8 {
  func eq(self: *u8, other: *u8) -> bool {
    *self == *other
  }
}

impl Eq for u8 {}

impl PartialOrd for u8 {
  func partial_cmp(self: *u8, other: *u8) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for u8 {
  func cmp(self: *u8, other: *u8) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for u16 {
  func eq(self: *u16, other: *u16) -> bool {
    *self == *other
  }
}

impl Eq for u16 {}

impl PartialOrd for u16 {
  func partial_cmp(self: *u16, other: *u16) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for u16 {
  func cmp(self: *u16, other: *u16) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for u32 {
  func eq(self: *u32, other: *u32) -> bool {
    *self == *other
  }
}

impl Eq for u32 {}

impl PartialOrd for u32 {
  func partial_cmp(self: *u32, other: *u32) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for u32 {
  func cmp(self: *u32, other: *u32) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for u64 {
  func eq(self: *u64, other: *u64) -> bool {
    *self == *other
  }
}

impl Eq for u64 {}

impl PartialOrd for u64 {
  func partial_cmp(self: *u64, other: *u64) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for u64 {
  func cmp(self: *u64, other: *u64) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for u128 {
  func eq(self: *u128, other: *u128) -> bool {
    *self == *other
  }
}

impl Eq for u128 {}

impl PartialOrd for u128 {
  func partial_cmp(self: *u128, other: *u128) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for u128 {
  func cmp(self: *u128, other: *u128) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for usize {
  func eq(self: *usize, other: *usize) -> bool {
    *self == *other
  }
}

impl Eq for usize {}

impl PartialOrd for usize {
  func partial_cmp(self: *usize, other: *usize) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for usize {
  func cmp(self: *usize, other: *usize) -> Ordering {
    if *self < *other {
      Ordering::Less
    } else if *self > *other {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl PartialEq for f32 {
  func eq(self: *f32, other: *f32) -> bool {
    *self == *other
  }
}

impl PartialOrd for f32 {
  func partial_cmp(self: *f32, other: *f32) -> Option<Ordering> {
    if *self < *other {
      Option::Some(Ordering::Less)
    } else if *self > *other {
      Option::Some(Ordering::Greater)
    } else if *self == *other {
      Option::Some(Ordering::Equal)
    } else {
      // One side is `NaN`, so no order relates them.
      Option::None
    }
  }
}

impl PartialEq for f64 {
  func eq(self: *f64, other: *f64) -> bool {
    *self == *other
  }
}

impl PartialOrd for f64 {
  func partial_cmp(self: *f64, other: *f64) -> Option<Ordering> {
    if *self < *other {
      Option::Some(Ordering::Less)
    } else if *self > *other {
      Option::Some(Ordering::Greater)
    } else if *self == *other {
      Option::Some(Ordering::Equal)
    } else {
      // One side is `NaN`, so no order relates them.
      Option::None
    }
  }
}
