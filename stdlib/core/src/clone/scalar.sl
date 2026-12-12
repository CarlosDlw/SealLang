//! Cloning for the scalar types.
//!
//! A scalar has no storage to share, so a copy is the value itself.

module clone;

impl Clone for bool {
  func clone(self: *bool) -> bool {
    *self
  }
}

impl Clone for char {
  func clone(self: *char) -> char {
    *self
  }
}

impl Clone for i8 {
  func clone(self: *i8) -> i8 {
    *self
  }
}

impl Clone for i16 {
  func clone(self: *i16) -> i16 {
    *self
  }
}

impl Clone for i32 {
  func clone(self: *i32) -> i32 {
    *self
  }
}

impl Clone for i64 {
  func clone(self: *i64) -> i64 {
    *self
  }
}

impl Clone for i128 {
  func clone(self: *i128) -> i128 {
    *self
  }
}

impl Clone for isize {
  func clone(self: *isize) -> isize {
    *self
  }
}

impl Clone for u8 {
  func clone(self: *u8) -> u8 {
    *self
  }
}

impl Clone for u16 {
  func clone(self: *u16) -> u16 {
    *self
  }
}

impl Clone for u32 {
  func clone(self: *u32) -> u32 {
    *self
  }
}

impl Clone for u64 {
  func clone(self: *u64) -> u64 {
    *self
  }
}

impl Clone for u128 {
  func clone(self: *u128) -> u128 {
    *self
  }
}

impl Clone for usize {
  func clone(self: *usize) -> usize {
    *self
  }
}

impl Clone for f32 {
  func clone(self: *f32) -> f32 {
    *self
  }
}

impl Clone for f64 {
  func clone(self: *f64) -> f64 {
    *self
  }
}
