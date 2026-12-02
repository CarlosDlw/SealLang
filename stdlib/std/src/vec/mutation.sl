module vec;

use alloc::Allocator;
use core::mem::forget;
use core::option::Option;
use core::ptr::drop_in_place;
use core::result::Result;

/// Swaps the two initialized elements through raw pointers.
func swap_at<T>(base: *raw mut T, left: usize, right: usize) {
  if left == right {
    return;
  }
  let temporary = unsafe { base.add(left).read() };
  unsafe {
    base.add(left).write(base.add(right).read());
    base.add(right).write(temporary);
  }
}

/// Reverses the half-open range `start..end` in place.
func reverse_range<T>(base: *raw mut T, start: usize, end: usize) {
  if end - start < 2 {
    return;
  }
  let mut left = start;
  let mut right = end - 1;
  while left < right {
    swap_at(base, left, right);
    left += 1;
    right -= 1;
  }
}

impl<T, A: Allocator> Vec<T, A> {
  /// Appends one element, growing when the capacity is exhausted.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func push(self: *mut Vec<T, A>, value: T) {
    if size_of::<T>() == 0 {
      if (*self).length == max_usize() {
        panic("Vec capacity overflow");
      }
      (*self).capacity = max_usize();
      forget(value);
      (*self).length += 1;
      return;
    }

    if (*self).length == (*self).capacity {
      self.reserve(1);
    }
    unsafe {
      (*self)
        .pointer
        .as_ptr()
        .add((*self).length)
        .write(value);
    }
    (*self).length += 1;
  }

  /// Fallible form of `push`.
  ///
  /// On failure the value is dropped and the vector is unchanged.
  public func try_push(
    self: *mut Vec<T, A>,
    value: T,
  ) -> Result<(), TryReserveError> {
    if size_of::<T>() == 0 {
      if (*self).length == max_usize() {
        return Result::Err(TryReserveError::CapacityOverflow);
      }
      (*self).capacity = max_usize();
      forget(value);
      (*self).length += 1;
      return Result::Ok(());
    }

    match self.try_reserve(1) {
      Result::Ok(_) => {
        unsafe {
          (*self)
            .pointer
            .as_ptr()
            .add((*self).length)
            .write(value);
        }
        (*self).length += 1;
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Removes and returns the last element, or `Option::None` when empty.
  public func pop(self: *mut Vec<T, A>) -> Option<T> {
    if (*self).length == 0 {
      return Option::None;
    }
    (*self).length -= 1;
    Option::Some(unsafe {
      (*self).pointer.as_ptr().add((*self).length).read()
    })
  }

  /// Inserts `value` at `index`, shifting the following elements right.
  ///
  /// # Panics
  ///
  /// Panics when `index > len()` or the vector cannot grow.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func insert(self: *mut Vec<T, A>, index: usize, value: T) {
    if index > (*self).length {
      panic("Vec insert index is out of bounds");
    }
    if (*self).length == (*self).capacity {
      self.reserve(1);
    }
    let base = (*self).pointer.as_ptr();
    if index < (*self).length {
      unsafe {
        base.add(index + 1).copy(
          base.add(index) as *raw T,
          (*self).length - index,
        );
      }
    }
    unsafe { base.add(index).write(value); }
    (*self).length += 1;
  }

  /// Fallible form of `insert`.
  ///
  /// On failure the vector is unchanged and `value` is dropped.
  ///
  /// # Panics
  ///
  /// Panics when `index > len()`. The panic reports the caller's source
  /// location.
  @track_caller
  public func try_insert(
    self: *mut Vec<T, A>,
    index: usize,
    value: T,
  ) -> Result<(), TryReserveError> {
    if index > (*self).length {
      panic("Vec insert index is out of bounds");
    }
    match self.try_reserve(1) {
      Result::Ok(_) => {
        let base = (*self).pointer.as_ptr();
        if index < (*self).length {
          unsafe {
            base.add(index + 1).copy(
              base.add(index) as *raw T,
              (*self).length - index,
            );
          }
        }
        unsafe { base.add(index).write(value); }
        (*self).length += 1;
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Removes and returns the element at `index`, shifting the tail left.
  ///
  /// # Panics
  ///
  /// Panics when `index >= len()`. The panic reports the caller's source
  /// location.
  @track_caller
  public func remove(self: *mut Vec<T, A>, index: usize) -> T {
    if index >= (*self).length {
      panic("Vec remove index is out of bounds");
    }
    let base = (*self).pointer.as_ptr();
    let value = unsafe { base.add(index).read() };
    if index + 1 < (*self).length {
      unsafe {
        base.add(index).copy(
          base.add(index + 1) as *raw T,
          (*self).length - index - 1,
        );
      }
    }
    (*self).length -= 1;
    value
  }

  /// Removes and returns the element at `index`, moving the last element into
  /// its place. This is O(1) and does not preserve order.
  ///
  /// # Panics
  ///
  /// Panics when `index >= len()`. The panic reports the caller's source
  /// location.
  @track_caller
  public func swap_remove(self: *mut Vec<T, A>, index: usize) -> T {
    if index >= (*self).length {
      panic("Vec swap_remove index is out of bounds");
    }
    let base = (*self).pointer.as_ptr();
    let value = unsafe { base.add(index).read() };
    let last = (*self).length - 1;
    if index != last {
      let tail = unsafe { base.add(last).read() };
      unsafe { base.add(index).write(tail); }
    }
    (*self).length = last;
    value
  }

  /// Swaps two elements in place.
  ///
  /// # Panics
  ///
  /// Panics when either index is out of bounds. The panic reports the caller's
  /// source location.
  @track_caller
  public func swap(self: *mut Vec<T, A>, left: usize, right: usize) {
    if left >= (*self).length || right >= (*self).length {
      panic("Vec swap index is out of bounds");
    }
    swap_at((*self).pointer.as_ptr(), left, right);
  }

  /// Shortens the vector to `new_len`, dropping the removed elements.
  ///
  /// A length larger than the current one is a no-op.
  public func truncate(self: *mut Vec<T, A>, new_len: usize) {
    if new_len >= (*self).length {
      return;
    }
    let base = (*self).pointer.as_ptr();
    let removed = (*self).length - new_len;
    unsafe {
      drop_in_place(raw_view(base.add(new_len).with_len(removed)));
    }
    (*self).length = new_len;
  }

  /// Removes every element, dropping each one.
  public func clear(self: *mut Vec<T, A>) {
    self.truncate(0);
  }

  /// Moves every element of `other` to the end of this vector.
  ///
  /// `other` keeps its allocation and becomes empty. On failure this vector and
  /// `other` are unchanged.
  ///
  /// # Panics
  ///
  /// Panics when this vector cannot grow. The panic reports the caller's source
  /// location.
  @track_caller
  public func append(self: *mut Vec<T, A>, other: *mut Vec<T, A>) {
    match self.try_append(other) {
      Result::Ok(_) => {}
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Fallible form of `append`.
  public func try_append(
    self: *mut Vec<T, A>,
    other: *mut Vec<T, A>,
  ) -> Result<(), TryReserveError> {
    let count = (*other).length;
    if count == 0 {
      return Result::Ok(());
    }
    match self.try_reserve(count) {
      Result::Ok(_) => {
        unsafe {
          (*self).pointer.as_ptr().add((*self).length).copy_nonoverlapping(
            (*other).pointer.as_ptr() as *raw T,
            count,
          );
        }
        (*self).length += count;
        (*other).length = 0;
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Copies every element of `values` to the end of this vector.
  ///
  /// # Panics
  ///
  /// Panics when the vector cannot grow. The panic reports the caller's source
  /// location.
  @track_caller
  public func extend_from_slice(self: *mut Vec<T, A>, values: *[T]) where T: Copy {
    let count = values.len();
    if count == 0 {
      return;
    }
    self.reserve(count);
    let data = (values as *raw [T]).data();
    unsafe {
      (*self).pointer.as_ptr().add((*self).length).copy_nonoverlapping(
        data,
        count,
      );
    }
    (*self).length += count;
  }

  /// Resizes the vector, filling new positions with `value`.
  ///
  /// Shrinking drops the removed elements.
  ///
  /// # Panics
  ///
  /// Panics when the vector cannot grow. The panic reports the caller's source
  /// location.
  @track_caller
  public func resize(
    self: *mut Vec<T, A>,
    new_len: usize,
    value: T,
  ) where T: Copy {
    if new_len > (*self).length {
      self.reserve(new_len - (*self).length);
      let base = (*self).pointer.as_ptr();
      let mut index = (*self).length;
      unsafe {
        while index < new_len {
          base.add(index).write(value);
          index += 1;
        }
      }
      (*self).length = new_len;
    } else {
      self.truncate(new_len);
    }
  }

  /// Overwrites every element with `value`.
  public func fill(self: *mut Vec<T, A>, value: T) where T: Copy {
    let base = (*self).pointer.as_ptr();
    let mut index = 0usize;
    unsafe {
      while index < (*self).length {
        base.add(index).write(value);
        index += 1;
      }
    }
  }

  /// Reverses the order of every element in place.
  public func reverse(self: *mut Vec<T, A>) {
    reverse_range((*self).pointer.as_ptr(), 0, (*self).length);
  }

  /// Rotates the vector left by `amount`, moving the first elements to the end.
  public func rotate_left(self: *mut Vec<T, A>, amount: usize) {
    let length = (*self).length;
    if length == 0 {
      return;
    }
    let shift = amount % length;
    if shift == 0 {
      return;
    }
    let base = (*self).pointer.as_ptr();
    reverse_range(base, 0, shift);
    reverse_range(base, shift, length);
    reverse_range(base, 0, length);
  }

  /// Rotates the vector right by `amount`, moving the last elements to the front.
  public func rotate_right(self: *mut Vec<T, A>, amount: usize) {
    let length = (*self).length;
    if length == 0 {
      return;
    }
    let shift = amount % length;
    if shift == 0 {
      return;
    }
    self.rotate_left(length - shift);
  }

  /// Returns a shared view of the first element, or `Option::None` when empty.
  public func first(self: *Vec<T, A>) -> Option<*T> {
    self.get(0)
  }

  /// Returns a shared view of the last element, or `Option::None` when empty.
  public func last(self: *Vec<T, A>) -> Option<*T> {
    if (*self).length == 0 {
      Option::None
    } else {
      self.get((*self).length - 1)
    }
  }

  /// Returns an exclusive view of the first element, or `Option::None` when
  /// empty.
  public func first_mut(self: *mut Vec<T, A>) -> Option<*mut T> {
    self.get_mut(0)
  }

  /// Returns an exclusive view of the last element, or `Option::None` when
  /// empty.
  public func last_mut(self: *mut Vec<T, A>) -> Option<*mut T> {
    if (*self).length == 0 {
      Option::None
    } else {
      self.get_mut((*self).length - 1)
    }
  }

  /// Returns a shared view of the element at `index`, or `Option::None` when the
  /// index is out of bounds.
  public func get(self: *Vec<T, A>, index: usize) -> Option<*T> {
    if index >= (*self).length {
      return Option::None;
    }
    let pointer = (*self).pointer.as_ptr() as *raw T;
    Option::Some(unsafe { owned_view(*self, pointer.add(index)) })
  }

  /// Returns an exclusive view of the element at `index`, or `Option::None` when
  /// the index is out of bounds.
  public func get_mut(self: *mut Vec<T, A>, index: usize) -> Option<*mut T> {
    if index >= (*self).length {
      return Option::None;
    }
    let pointer = (*self).pointer.as_ptr();
    Option::Some(unsafe { owned_view(*self, pointer.add(index)) })
  }

  /// Returns a shared view of the element at `index` without a bounds check.
  ///
  /// # Safety
  ///
  /// `index` must be less than `len()`.
  public unsafe func get_unchecked(self: *Vec<T, A>, index: usize) -> *T {
    let pointer = (*self).pointer.as_ptr() as *raw T;
    unsafe { owned_view(*self, pointer.add(index)) }
  }

  /// Returns an exclusive view of the element at `index` without a bounds check.
  ///
  /// # Safety
  ///
  /// `index` must be less than `len()`, and no other access may overlap the
  /// returned view.
  public unsafe func get_unchecked_mut(
    self: *mut Vec<T, A>,
    index: usize,
  ) -> *mut T {
    let pointer = (*self).pointer.as_ptr();
    unsafe { owned_view(*self, pointer.add(index)) }
  }

  /// Splits the initialized elements at `index` and returns both shared views.
  ///
  /// # Panics
  ///
  /// Panics when `index > len()`. The panic reports the caller's source
  /// location.
  @track_caller
  public func split_at(self: *Vec<T, A>, index: usize) -> (*[T], *[T]) {
    let length = (*self).length;
    if index > length {
      panic("Vec split_at index is out of bounds");
    }
    let base = (*self).pointer.as_ptr() as *raw T;
    let left = unsafe { owned_view(*self, base.with_len(index)) };
    let right = unsafe { owned_view(*self, base.add(index).with_len(length - index)) };
    (left, right)
  }
}
