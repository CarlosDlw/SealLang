//! Cloning for the core aggregates.
//!
//! Each element is cloned, so the copy owns its own values. A tuple clones each
//! field in place; a type that shares storage must not be cloned through it.

module clone;

use cmp::Ordering;
use option::Option;
use result::Result;

impl Clone for () {
  func clone(self: *()) -> () {
    ()
  }
}

impl Clone for Ordering {
  func clone(self: *Ordering) -> Ordering {
    match self {
      Ordering::Less => Ordering::Less,
      Ordering::Equal => Ordering::Equal,
      Ordering::Greater => Ordering::Greater,
    }
  }
}

impl<T: Clone> Clone for Option<T> {
  func clone(self: *Option<T>) -> Option<T> {
    match self {
      Option::Some(value) => Option::Some((*value).clone()),
      Option::None => Option::None,
    }
  }
}

impl<T: Clone, E: Clone> Clone for Result<T, E> {
  func clone(self: *Result<T, E>) -> Result<T, E> {
    match self {
      Result::Ok(value) => Result::Ok((*value).clone()),
      Result::Err(error) => Result::Err((*error).clone()),
    }
  }
}

impl<A: Clone> Clone for (A,) {
  func clone(self: *(A,)) -> (A,) {
    ((*self).0.clone(),)
  }
}

impl<A: Clone, B: Clone> Clone for (A, B) {
  func clone(self: *(A, B)) -> (A, B) {
    ((*self).0.clone(), (*self).1.clone())
  }
}

impl<A: Clone, B: Clone, C: Clone> Clone for (A, B, C) {
  func clone(self: *(A, B, C)) -> (A, B, C) {
    ((*self).0.clone(), (*self).1.clone(), (*self).2.clone())
  }
}

impl<A: Clone, B: Clone, C: Clone, D: Clone> Clone for (A, B, C, D) {
  func clone(self: *(A, B, C, D)) -> (A, B, C, D) {
    (
      (*self).0.clone(),
      (*self).1.clone(),
      (*self).2.clone(),
      (*self).3.clone(),
    )
  }
}

impl<A: Clone, B: Clone, C: Clone, D: Clone, E: Clone> Clone for (A, B, C, D, E) {
  func clone(self: *(A, B, C, D, E)) -> (A, B, C, D, E) {
    (
      (*self).0.clone(),
      (*self).1.clone(),
      (*self).2.clone(),
      (*self).3.clone(),
      (*self).4.clone(),
    )
  }
}
