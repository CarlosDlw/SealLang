//! Cloning for borrowed text.
//!
//! `*str` is a view, not an owner: the copy is the same view, and the bytes stay
//! alive as long as the original borrow does.

module clone;

impl Clone for *str {
  func clone(self: **str) -> *str {
    *self
  }
}
