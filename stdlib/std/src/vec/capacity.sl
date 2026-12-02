module vec;

use alloc::Allocator;
use core::ptr::NonNull;
use core::result::Result;

/// Returns the panic message for a failed reservation.
func reserve_message(error: TryReserveError) -> *str {
  match error {
    TryReserveError::CapacityOverflow => "Vec capacity overflow",
    TryReserveError::AllocationFailed => "Vec allocation failed",
  }
}

impl<T, A: Allocator> Vec<T, A> {
  /// Reserves `additional` elements, growing through the backend.
  ///
  /// On failure the vector keeps its pointer, length, and capacity, and every
  /// initialized element stays live.
  internal func try_grow(
    self: *mut Vec<T, A>,
    additional: usize,
    exact: bool,
  ) -> Result<(), TryReserveError> {
    if additional == 0 {
      return Result::Ok(());
    }

    let length = (*self).length;
    let required = length.wrapping_add(additional);
    if required < length {
      return Result::Err(TryReserveError::CapacityOverflow);
    }
    if required <= (*self).capacity {
      return Result::Ok(());
    }

    if size_of::<T>() == 0 {
      (*self).capacity = max_usize();
      return Result::Ok(());
    }

    let target = if exact {
      required
    } else {
      match grown_capacity::<T>((*self).capacity, required) {
        Result::Ok(target) => target,
        Result::Err(error) => {
          return Result::Err(error);
        }
      }
    };

    let new_layout = match layout_for::<T>(target) {
      Result::Ok(layout) => layout,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    if (*self).capacity == 0 {
      match unsafe { (*self).allocator.allocate(new_layout) } {
        Result::Ok(pointer) => {
          (*self).pointer = unsafe { NonNull::new_unchecked(pointer as *raw mut T) };
          (*self).capacity = target;
          Result::Ok(())
        }
        Result::Err(_) => Result::Err(TryReserveError::AllocationFailed),
      }
    } else {
      let old_layout = match layout_for::<T>((*self).capacity) {
        Result::Ok(layout) => layout,
        Result::Err(error) => {
          return Result::Err(error);
        }
      };
      match unsafe {
        (*self).allocator.reallocate(
          (*self).pointer.as_ptr() as *raw mut u8,
          old_layout,
          new_layout,
        )
      } {
        Result::Ok(pointer) => {
          (*self).pointer = unsafe { NonNull::new_unchecked(pointer as *raw mut T) };
          (*self).capacity = target;
          Result::Ok(())
        }
        Result::Err(_) => Result::Err(TryReserveError::AllocationFailed),
      }
    }
  }

  /// Reserves space for at least `additional` more elements.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func reserve(self: *mut Vec<T, A>, additional: usize) {
    match self.try_reserve(additional) {
      Result::Ok(_) => {}
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Reserves space for exactly `additional` more elements.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func reserve_exact(self: *mut Vec<T, A>, additional: usize) {
    match self.try_reserve_exact(additional) {
      Result::Ok(_) => {}
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Fallible form of `reserve`.
  public func try_reserve(
    self: *mut Vec<T, A>,
    additional: usize,
  ) -> Result<(), TryReserveError> {
    self.try_grow(additional, false)
  }

  /// Fallible form of `reserve_exact`.
  public func try_reserve_exact(
    self: *mut Vec<T, A>,
    additional: usize,
  ) -> Result<(), TryReserveError> {
    self.try_grow(additional, true)
  }

  /// Shrinks the allocation to at least `min_capacity` and at least the length.
  ///
  /// A target larger than or equal to the current capacity is a no-op. Shrinking
  /// to zero releases the block and restores the aligned dangling pointer.
  ///
  /// # Panics
  ///
  /// Panics when the new layout overflows or the backend cannot resize.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func shrink_to(self: *mut Vec<T, A>, min_capacity: usize) {
    match self.try_shrink_to(min_capacity) {
      Result::Ok(_) => {}
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Fallible form of `shrink_to`.
  public func try_shrink_to(
    self: *mut Vec<T, A>,
    min_capacity: usize,
  ) -> Result<(), TryReserveError> {
    if size_of::<T>() == 0 {
      return Result::Ok(());
    }

    let length = (*self).length;
    let target = if length > min_capacity { length } else { min_capacity };
    if target >= (*self).capacity {
      return Result::Ok(());
    }

    if target == 0 {
      let layout = match layout_for::<T>((*self).capacity) {
        Result::Ok(layout) => layout,
        Result::Err(error) => {
          return Result::Err(error);
        }
      };
      unsafe {
        (*self)
          .allocator
          .deallocate((*self).pointer.as_ptr() as *raw mut u8, layout);
      }
      (*self).pointer = dangling::<T>();
      (*self).capacity = 0;
      return Result::Ok(());
    }

    let new_layout = match layout_for::<T>(target) {
      Result::Ok(layout) => layout,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };
    let old_layout = match layout_for::<T>((*self).capacity) {
      Result::Ok(layout) => layout,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    match unsafe {
      (*self).allocator.reallocate(
        (*self).pointer.as_ptr() as *raw mut u8,
        old_layout,
        new_layout,
      )
    } {
      Result::Ok(pointer) => {
        (*self).pointer = unsafe { NonNull::new_unchecked(pointer as *raw mut T) };
        (*self).capacity = target;
        Result::Ok(())
      }
      Result::Err(_) => Result::Err(TryReserveError::AllocationFailed),
    }
  }

  /// Shrinks the allocation to the current length.
  ///
  /// # Panics
  ///
  /// Panics when the backend cannot resize. The panic reports the caller's
  /// source location.
  @track_caller
  public func shrink_to_fit(self: *mut Vec<T, A>) {
    self.shrink_to(0);
  }

  /// Fallible form of `shrink_to_fit`.
  public func try_shrink_to_fit(
    self: *mut Vec<T, A>,
  ) -> Result<(), TryReserveError> {
    self.try_shrink_to(0)
  }

  /// Sets the number of initialized elements.
  ///
  /// # Safety
  ///
  /// `new_len` must not exceed the capacity, every element in `0..new_len` must
  /// be initialized, and any element beyond the old length must have been
  /// written before the call. Shrinking does not drop the removed elements; the
  /// caller must drop them first.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public unsafe func set_len(self: *mut Vec<T, A>, new_len: usize) {
    if new_len > (*self).capacity {
      panic("Vec set_len exceeds capacity");
    }
    (*self).length = new_len;
  }
}
