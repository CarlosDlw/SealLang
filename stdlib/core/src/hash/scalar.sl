//! `Hash` for the scalar types, text, slices, and `Ordering`.
//!
//! Text and a slice of values end with a terminator byte, or a length word, so
//! two different sequences never feed the same bytes: `["ab", "c"]` and
//! `["a", "bc"]` stay different.

module hash;

use cmp::Ordering;

impl Hash for u8 {
  func hash<H: Hasher>(self: *u8, state: *mut H) {
    (*state).write_u8(*self);
  }
}

impl Hash for u16 {
  func hash<H: Hasher>(self: *u16, state: *mut H) {
    (*state).write_u16(*self);
  }
}

impl Hash for u32 {
  func hash<H: Hasher>(self: *u32, state: *mut H) {
    (*state).write_u32(*self);
  }
}

impl Hash for u64 {
  func hash<H: Hasher>(self: *u64, state: *mut H) {
    (*state).write_u64(*self);
  }
}

impl Hash for u128 {
  func hash<H: Hasher>(self: *u128, state: *mut H) {
    (*state).write_u128(*self);
  }
}

impl Hash for usize {
  func hash<H: Hasher>(self: *usize, state: *mut H) {
    (*state).write_usize(*self);
  }
}

impl Hash for i8 {
  func hash<H: Hasher>(self: *i8, state: *mut H) {
    (*state).write_i8(*self);
  }
}

impl Hash for i16 {
  func hash<H: Hasher>(self: *i16, state: *mut H) {
    (*state).write_i16(*self);
  }
}

impl Hash for i32 {
  func hash<H: Hasher>(self: *i32, state: *mut H) {
    (*state).write_i32(*self);
  }
}

impl Hash for i64 {
  func hash<H: Hasher>(self: *i64, state: *mut H) {
    (*state).write_i64(*self);
  }
}

impl Hash for i128 {
  func hash<H: Hasher>(self: *i128, state: *mut H) {
    (*state).write_i128(*self);
  }
}

impl Hash for isize {
  func hash<H: Hasher>(self: *isize, state: *mut H) {
    (*state).write_isize(*self);
  }
}

impl Hash for bool {
  func hash<H: Hasher>(self: *bool, state: *mut H) {
    let tag = match *self {
      false => 0u8,
      true => 1u8,
    };
    (*state).write_u8(tag);
  }
}

impl Hash for char {
  func hash<H: Hasher>(self: *char, state: *mut H) {
    (*state).write_u32((*self).to_u32());
  }
}

impl Hash for Ordering {
  func hash<H: Hasher>(self: *Ordering, state: *mut H) {
    let tag = match *self {
      Ordering::Less => 0u8,
      Ordering::Equal => 1u8,
      Ordering::Greater => 2u8,
    };
    (*state).write_u8(tag);
  }
}

impl Hash for *str {
  func hash<H: Hasher>(self: **str, state: *mut H) {
    let text = *self;
    (*state).write(text.as_bytes());
    // A terminator keeps `"ab"` and `"a"` from sharing a prefix state.
    (*state).write_u8(0xffu8);
  }
}

impl<T: Hash> Hash for *[T] {
  func hash<H: Hasher>(self: **[T], state: *mut H) {
    let values = *self;
    (*state).write_usize(values.len());
    let mut index = 0usize;
    while index < values.len() {
      values[index].hash(state);
      index += 1;
    }
  }
}
