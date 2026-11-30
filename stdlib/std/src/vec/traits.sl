module vec;

use alloc::Allocator;
use core::option::Option;
use core::ptr::drop_in_place;
use core::result::Result;

impl<T, A: Allocator> Drop for Vec<T, A> {
  func drop(self: *mut Vec<T, A>) {
    let length = (*self).length;
    let capacity = (*self).capacity;
    let base = (*self).pointer.as_ptr();

    if length != 0 {
      unsafe {
        drop_in_place(raw_view(base.with_len(length)));
      }
      (*self).length = 0;
    }

    if size_of::<T>() != 0 && capacity != 0 {
      let layout = match layout_for::<T>(capacity) {
        Result::Ok(layout) => layout,
        Result::Err(_) => panic("Vec drop layout overflow"),
      };
      unsafe {
        (*self).allocator.deallocate(base as *raw mut u8, layout);
      }
      (*self).capacity = 0;
    }
  }
}

impl<T, A: Allocator> Deref for Vec<T, A> {
  type Target = [T];

  func deref(self: *Vec<T, A>) -> *[T] {
    self.as_slice()
  }
}

impl<T, A: Allocator> DerefMut for Vec<T, A> {
  func deref_mut(self: *mut Vec<T, A>) -> *mut [T] {
    self.as_mut_slice()
  }
}

impl<T, A: Allocator> Index<usize> for Vec<T, A> {
  type Output = T;

  func index(self: *Vec<T, A>, index: usize) -> *T {
    match self.get(index) {
      Option::Some(value) => value,
      Option::None => panic("Vec index is out of bounds"),
    }
  }
}

impl<T, A: Allocator> IndexMut<usize> for Vec<T, A> {
  func index_mut(self: *mut Vec<T, A>, index: usize) -> *mut T {
    match self.get_mut(index) {
      Option::Some(value) => value,
      Option::None => panic("Vec index is out of bounds"),
    }
  }
}

impl<T, A: Allocator> Vec<T, A> {
  /// Keeps the elements for which `keep` returns `true`, preserving order.
  ///
  /// The predicate receives an exclusive view of the current element and may
  /// inspect or modify it. Removed elements are dropped.
  public func retain<F: FnMut(*mut T) -> bool>(self: *mut Vec<T, A>, keep: F) {
    let mut keep = keep;
    let length = (*self).length;
    let base = (*self).pointer.as_ptr();
    let mut read_index = 0usize;
    let mut write_index = 0usize;

    while read_index < length {
      let raw = unsafe { base.add(read_index) };
      let item = unsafe { owned_view(*self, raw) };
      if keep(item) {
        if read_index != write_index {
          unsafe {
            base.add(write_index).write(raw.read());
          }
        }
        write_index += 1;
      } else {
        unsafe {
          drop_in_place(raw_view(raw.with_len(1)));
        }
      }
      read_index += 1;
    }

    (*self).length = write_index;
  }
}
