module vec;

use alloc::Allocator;
use alloc::Global;
use core::ptr::drop_in_place;

/// A non-allocating iterator over shared element views.
public struct Iter<T> {
  slice: *[T],
  index: usize,
}

/// A non-allocating iterator over exclusive element views.
public struct IterMut<T> {
  slice: *mut [T],
  index: usize,
}

/// An owning iterator over a vector's elements.
///
/// The wrapped vector keeps the allocation alive; every element before `start`
/// has already been moved out.
public struct IntoIter<T, A = Global> {
  vector: Vec<T, A>,
  start: usize,
}

impl<T, A: Allocator> Vec<T, A> {
  /// Returns an iterator over shared element views.
  public func iter(self: *Vec<T, A>) -> Iter<T> {
    Iter { slice: self.as_slice(), index: 0 }
  }

  /// Returns an iterator over exclusive element views.
  public func iter_mut(self: *mut Vec<T, A>) -> IterMut<T> {
    IterMut { slice: self.as_mut_slice(), index: 0 }
  }

  /// Consumes the vector and returns an iterator over its elements.
  public func into_iter(self: Vec<T, A>) -> IntoIter<T, A> {
    IntoIter { vector: self, start: 0 }
  }
}

impl<T> Iterator for Iter<T> {
  type Item = *T;

  func has_next(self: *Iter<T>) -> bool {
    (*self).index < (*self).slice.len()
  }

  func next(self: *mut Iter<T>) -> *T {
    let index = (*self).index;
    if index >= (*self).slice.len() {
      panic("Vec iterator is exhausted");
    }
    let slice = (*self).slice as *raw [T];
    let pointer = slice.data();
    (*self).index = index + 1;
    unsafe { owned_view((*self).slice, pointer.add(index)) }
  }
}

impl<T> Iterator for IterMut<T> {
  type Item = *mut T;

  func has_next(self: *IterMut<T>) -> bool {
    (*self).index < (*self).slice.len()
  }

  func next(self: *mut IterMut<T>) -> *mut T {
    let index = (*self).index;
    if index >= (*self).slice.len() {
      panic("Vec iterator is exhausted");
    }
    let slice = (*self).slice as *raw mut [T];
    let pointer = slice.data();
    (*self).index = index + 1;
    unsafe { owned_view((*self).slice, pointer.add(index)) }
  }
}

impl<T, A: Allocator> Iterator for IntoIter<T, A> {
  type Item = T;

  func has_next(self: *IntoIter<T, A>) -> bool {
    (*self).start < (*self).vector.length
  }

  func next(self: *mut IntoIter<T, A>) -> T {
    if (*self).start >= (*self).vector.length {
      panic("Vec iterator is exhausted");
    }
    let value = unsafe {
      (*self)
        .vector
        .pointer
        .as_ptr()
        .add((*self).start)
        .read()
    };
    (*self).start += 1;
    value
  }
}

impl<T, A: Allocator> Drop for IntoIter<T, A> {
  func drop(self: *mut IntoIter<T, A>) {
    let length = (*self).vector.length;
    let start = (*self).start;
    if start < length {
      let base = (*self).vector.pointer.as_ptr();
      unsafe {
        drop_in_place(raw_view(base.add(start).with_len(length - start)));
      }
    }
    (*self).vector.length = 0;
  }
}

impl<T, A: Allocator> IntoIterator for Vec<T, A> {
  type Item = T;
  type IntoIter = IntoIter<T, A>;

  func iter(self: Vec<T, A>) -> IntoIter<T, A> {
    self.into_iter()
  }
}

impl<T, A: Allocator> IntoIterator for *Vec<T, A> {
  type Item = *T;
  type IntoIter = Iter<T>;

  func iter(self: *Vec<T, A>) -> Iter<T> {
    self.iter()
  }
}

impl<T, A: Allocator> IntoIterator for *mut Vec<T, A> {
  type Item = *mut T;
  type IntoIter = IterMut<T>;

  func iter(self: *mut Vec<T, A>) -> IterMut<T> {
    self.iter_mut()
  }
}
