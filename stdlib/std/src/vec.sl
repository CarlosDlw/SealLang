module vec;

use alloc::Allocator;
use alloc::Global;
use alloc::Layout;
use core::default::Default;
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::mem::MaybeUninit;
use core::option::Option;
use core::ptr::NonNull;
use core::result::Result;

/// A contiguous, growable array that owns its elements.
///
/// `Vec<T, A = Global>` stores the only pointer to an allocation created through
/// the backend `A`, the number of initialized elements, and the element
/// capacity. The allocation holds `capacity` elements of storage; only the first
/// `length` are initialized. The vector releases the block exactly once and drops
/// every initialized element exactly once.
///
/// An empty vector has a non-null, aligned dangling pointer, zero length, and
/// zero capacity. A zero-sized element never allocates: its capacity is
/// `usize::MAX`, and the pointer stays the aligned dangling address. A vector
/// that has capacity but no elements still owns its block.
///
/// Growth goes through `Allocator::reallocate`, so `Global` can resize in place
/// and a custom backend can choose its policy. A failed reserve leaves the
/// vector unchanged. The fallible methods return `TryReserveError`; the
/// `push`, `reserve`, `with_capacity`, `insert`, `append`, and `split_off`
/// conveniences panic when the request cannot be satisfied.
///
/// `Vec` is not `Copy`, has no implicit clone, and exposes views through
/// `as_slice`/`as_mut_slice`. The views borrow the vector, so a push, resize,
/// move, or drop cannot overlap a live view.
public struct Vec<T, A = Global> {
  pointer: NonNull<T>,
  length: usize,
  capacity: usize,
  allocator: A,
}

/// The reason a vector could not reserve additional storage.
public enum TryReserveError {
  /// The requested element count cannot form a valid `Layout`.
  CapacityOverflow,
  /// The backend returned `AllocError`.
  AllocationFailed,
}

impl Format<Human> for TryReserveError {
  func fmt(self: *TryReserveError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text(match self {
      TryReserveError::CapacityOverflow => "the requested capacity is too large",
      TryReserveError::AllocationFailed => "the allocator could not provide memory",
    })
  }
}

impl Format<Developer> for TryReserveError {
  func fmt(self: *TryReserveError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text(match self {
      TryReserveError::CapacityOverflow => "TryReserveError::CapacityOverflow",
      TryReserveError::AllocationFailed => "TryReserveError::AllocationFailed",
    })
  }
}

impl<'a> Error<'a> for TryReserveError {}

/// Returns a non-null, aligned dangling pointer for an empty `T` vector.
func dangling<T>() -> NonNull<T> {
  let pointer = align_of::<T>() as *raw mut T;
  unsafe { NonNull::new_unchecked(pointer) }
}

/// Returns the largest value of `usize` without an associated constant.
func max_usize() -> usize {
  0usize.wrapping_sub(1)
}

/// Returns the first non-zero capacity for an element of this size.
///
/// Small elements grow in larger first steps; a large element starts at one so
/// the first allocation does not multiply the payload size by four.
func initial_capacity<T>() -> usize {
  let element = size_of::<T>();
  if element == 0 {
    max_usize()
  } else if element == 1 {
    8
  } else if element <= 1024 {
    4
  } else {
    1
  }
}

/// Builds the layout for `capacity` elements, mapping an invalid multiplication
/// to the vector's capacity-overflow error.
func layout_for<T>(capacity: usize) -> Result<Layout, TryReserveError> {
  match Layout::array::<T>(capacity) {
    Result::Ok(layout) => Result::Ok(layout),
    Result::Err(_) => Result::Err(TryReserveError::CapacityOverflow),
  }
}

/// Returns the capacity a reserve should request.
///
/// The result is at least `required` and at least twice the current capacity,
/// with the first growth using `initial_capacity`. When the doubled value
/// overflows, the exact requirement is used instead. The caller still validates
/// the result through `layout_for`.
func grown_capacity<T>(
  current: usize,
  required: usize,
) -> Result<usize, TryReserveError> {
  if size_of::<T>() == 0 {
    return Result::Ok(max_usize());
  }
  if required <= current {
    return Result::Ok(current);
  }

  let doubled = if current == 0 {
    initial_capacity::<T>()
  } else {
    current.wrapping_mul(2)
  };
  let target = if doubled > required { doubled } else { required };

  match layout_for::<T>(target) {
    Result::Ok(_) => Result::Ok(target),
    Result::Err(_) => {
      if target == required {
        Result::Err(TryReserveError::CapacityOverflow)
      } else {
        match layout_for::<T>(required) {
          Result::Ok(_) => Result::Ok(required),
          Result::Err(_) => Result::Err(TryReserveError::CapacityOverflow),
        }
      }
    }
  }
}

impl<T> Vec<T> {
  /// Creates an empty vector on the global heap without allocating.
  public func new() -> Vec<T> {
    Vec::<T>::new_in(Global {})
  }

  /// Creates an empty vector with space for `capacity` elements.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the global heap cannot satisfy the
  /// request. Use `try_with_capacity` for the fallible form. The panic reports
  /// the caller's source location.
  @track_caller
  public func with_capacity(capacity: usize) -> Vec<T> {
    match Vec::<T>::try_with_capacity(capacity) {
      Result::Ok(vector) => vector,
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Creates an empty vector with space for `capacity` elements, or returns the
  /// reason the allocation could not be made.
  public func try_with_capacity(
    capacity: usize,
  ) -> Result<Vec<T>, TryReserveError> {
    Vec::<T>::try_with_capacity_in(capacity, Global {})
  }

  /// Copies a slice into a new global vector.
  ///
  /// The destination is an independent allocation; the source remains usable.
  public func from_slice(
    values: *[T],
  ) -> Result<Vec<T>, TryReserveError> where T: Copy {
    Vec::from_slice_in(values, Global {})
  }

  /// Creates a global vector with `count` copies of `value`.
  public func from_elem(
    value: T,
    count: usize,
  ) -> Result<Vec<T>, TryReserveError> where T: Copy {
    Vec::from_elem_in(value, count, Global {})
  }

  /// Splits the vector at `at` and returns the tail as a new global vector.
  ///
  /// The first `at` elements stay in `self`; the remaining elements move into
  /// the returned vector. The allocation of `self` is not changed.
  ///
  /// # Panics
  ///
  /// Panics when `at > len()` or the new allocation fails. The panic reports the
  /// caller's source location.
  @track_caller
  public func split_off(self: *mut Vec<T>, at: usize) -> Vec<T> {
    match self.try_split_off(at) {
      Result::Ok(tail) => tail,
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Fallible form of `split_off` for the global heap.
  public func try_split_off(
    self: *mut Vec<T>,
    at: usize,
  ) -> Result<Vec<T>, TryReserveError> {
    self.try_split_off_in(at, Global {})
  }

  /// Consumes the vector and returns its pointer, length, and capacity.
  ///
  /// The allocation is leaked on purpose. The caller must rebuild an owning
  /// vector with `from_raw_parts`, or release the block through `Global` with the
  /// exact layout that created it.
  public func into_raw_parts(self: Vec<T>) -> (*raw mut T, usize, usize) {
    let pointer = self.pointer.as_ptr();
    let length = self.length;
    let capacity = self.capacity;
    core::mem::forget(self);
    (pointer, length, capacity)
  }

  /// Rebuilds a global vector from a block previously returned by
  /// `into_raw_parts`.
  ///
  /// # Safety
  ///
  /// `pointer`, `length`, and `capacity` must describe one live block allocated
  /// by `Global` with `Layout::array::<T>(capacity)`, the first `length`
  /// elements must be initialized, and no other owner may release the block.
  /// `length` must not exceed `capacity`.
  public unsafe func from_raw_parts(
    pointer: *raw mut T,
    length: usize,
    capacity: usize,
  ) -> Vec<T> {
    unsafe { Vec::from_raw_parts_in(pointer, length, capacity, Global {}) }
  }
}

impl<T, A: Allocator> Vec<T, A> {
  /// Creates an empty vector through `allocator` without allocating.
  public func new_in(allocator: A) -> Vec<T, A> {
    Vec {
      pointer: dangling::<T>(),
      length: 0,
      capacity: if size_of::<T>() == 0 { max_usize() } else { 0 },
      allocator: allocator,
    }
  }

  /// Creates an empty vector with space for `capacity` elements.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or `allocator` cannot satisfy the request.
  /// The panic reports the caller's source location.
  @track_caller
  public func with_capacity_in(capacity: usize, allocator: A) -> Vec<T, A> {
    match Vec::<T, A>::try_with_capacity_in(capacity, allocator) {
      Result::Ok(vector) => vector,
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Creates an empty vector with space for `capacity` elements, or returns the
  /// reason the allocation could not be made.
  public func try_with_capacity_in(
    capacity: usize,
    allocator: A,
  ) -> Result<Vec<T, A>, TryReserveError> {
    let mut allocator = allocator;
    if size_of::<T>() == 0 {
      return Result::Ok(Vec {
        pointer: dangling::<T>(),
        length: 0,
        capacity: max_usize(),
        allocator: allocator,
      });
    }

    if capacity == 0 {
      return Result::Ok(Vec {
        pointer: dangling::<T>(),
        length: 0,
        capacity: 0,
        allocator: allocator,
      });
    }

    let layout = match layout_for::<T>(capacity) {
      Result::Ok(layout) => layout,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    match unsafe { allocator.allocate(layout) } {
      Result::Ok(pointer) => Result::Ok(Vec {
        pointer: unsafe { NonNull::new_unchecked(pointer as *raw mut T) },
        length: 0,
        capacity: capacity,
        allocator: allocator,
      }),
      Result::Err(_) => Result::Err(TryReserveError::AllocationFailed),
    }
  }

  /// Copies a slice into a new vector through `allocator`.
  public func from_slice_in(
    values: *[T],
    allocator: A,
  ) -> Result<Vec<T, A>, TryReserveError> where T: Copy {
    let count = values.len();
    let mut vector = match Vec::<T, A>::try_with_capacity_in(count, allocator) {
      Result::Ok(vector) => vector,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    if count != 0 {
      let data = (values as *raw [T]).data();
      unsafe {
        vector
          .pointer
          .as_ptr()
          .copy_nonoverlapping(data, count);
      }
      vector.length = count;
    }
    Result::Ok(vector)
  }

  /// Creates a vector with `count` copies of `value` through `allocator`.
  public func from_elem_in(
    value: T,
    count: usize,
    allocator: A,
  ) -> Result<Vec<T, A>, TryReserveError> where T: Copy {
    let mut vector = match Vec::<T, A>::try_with_capacity_in(count, allocator) {
      Result::Ok(vector) => vector,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    if count != 0 {
      let base = vector.pointer.as_ptr();
      let mut index = 0usize;
      unsafe {
        while index < count {
          base.add(index).write(value);
          index += 1;
        }
      }
      vector.length = count;
    }
    Result::Ok(vector)
  }

  /// Splits the vector at `at`, moving the tail into a new vector allocated
  /// through `allocator`.
  ///
  /// On failure `self` is unchanged and no element is moved.
  ///
  /// # Panics
  ///
  /// Panics when `at > len()`. The panic reports the caller's source location.
  @track_caller
  public func try_split_off_in(
    self: *mut Vec<T, A>,
    at: usize,
    allocator: A,
  ) -> Result<Vec<T, A>, TryReserveError> {
    let length = (*self).length;
    if at > length {
      panic("Vec split_off index is out of bounds");
    }

    let tail = length - at;
    let mut other = match Vec::<T, A>::try_with_capacity_in(tail, allocator) {
      Result::Ok(vector) => vector,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };

    if tail != 0 {
      unsafe {
        other.pointer.as_ptr().copy_nonoverlapping(
          ((*self).pointer.as_ptr() as *raw T).add(at),
          tail,
        );
      }
      other.length = tail;
      (*self).length = at;
    }
    Result::Ok(other)
  }

  /// Returns the number of initialized elements.
  public func len(self: *Vec<T, A>) -> usize {
    (*self).length
  }

  /// Returns the number of elements the allocation can hold without growing.
  public func capacity(self: *Vec<T, A>) -> usize {
    (*self).capacity
  }

  /// Reports whether the vector contains no elements.
  public func is_empty(self: *Vec<T, A>) -> bool {
    (*self).length == 0
  }

  /// Returns a shared view of every initialized element.
  ///
  /// The view borrows the vector, so no push, resize, move, or drop may overlap
  /// its lifetime.
  public func as_slice(self: *Vec<T, A>) -> *[T] {
    let pointer = (*self).pointer.as_ptr() as *raw T;
    unsafe { owned_view(*self, pointer.with_len((*self).length)) }
  }

  /// Returns an exclusive view of every initialized element.
  ///
  /// The view borrows the vector exclusively; no other access, push, move, or
  /// drop may overlap its lifetime.
  public func as_mut_slice(self: *mut Vec<T, A>) -> *mut [T] {
    let pointer = (*self).pointer.as_ptr();
    unsafe { owned_view(*self, pointer.with_len((*self).length)) }
  }

  /// Returns the raw shared address of the first element.
  ///
  /// The pointer is valid for `capacity()` elements of storage, but only the
  /// first `len()` are initialized. Dereferencing it is `unsafe` and it carries
  /// no loan.
  public func as_ptr(self: *Vec<T, A>) -> *raw T {
    (*self).pointer.as_ptr() as *raw T
  }

  /// Returns the raw mutable address of the first element.
  ///
  /// The pointer is valid for `capacity()` elements of storage, but only the
  /// first `len()` are initialized. Dereferencing it is `unsafe` and it carries
  /// no loan.
  public func as_mut_ptr(self: *mut Vec<T, A>) -> *raw mut T {
    (*self).pointer.as_ptr()
  }

  /// Returns the uninitialized spare capacity as a mutable view.
  ///
  /// The view covers `capacity() - len()` elements and borrows the vector
  /// exclusively. Every write through it remains `unsafe`.
  public func spare_capacity_mut(
    self: *mut Vec<T, A>,
  ) -> *mut [MaybeUninit<T>] {
    let spare = (*self).capacity - (*self).length;
    let pointer = (*self).pointer.as_ptr() as *raw mut MaybeUninit<T>;
    unsafe { owned_view(*self, pointer.with_len(spare)) }
  }

  /// Rebuilds a vector from a block previously returned by `into_raw_parts`.
  ///
  /// # Safety
  ///
  /// `pointer`, `length`, and `capacity` must describe one live block allocated
  /// through `allocator` with `Layout::array::<T>(capacity)`, the first `length`
  /// elements must be initialized, and no other owner may release the block.
  /// `length` must not exceed `capacity`. A violated precondition panics at the
  /// caller's source location.
  @track_caller
  public unsafe func from_raw_parts_in(
    pointer: *raw mut T,
    length: usize,
    capacity: usize,
    allocator: A,
  ) -> Vec<T, A> {
    if length > capacity {
      panic("Vec from_raw_parts length exceeds capacity");
    }
    let pointer = match NonNull::new(pointer) {
      Option::Some(pointer) => pointer,
      Option::None => panic("Vec from_raw_parts pointer is null"),
    };
    Vec {
      pointer: pointer,
      length: length,
      capacity: capacity,
      allocator: allocator,
    }
  }
}

impl<T> Default for Vec<T> {
  /// Creates an empty vector on the global heap.
  func default() -> Vec<T> {
    Vec::<T>::new()
  }
}

/// Creates a one-element vector on the global heap.
///
/// This is the definition-site helper of `vec!`: the first value fixes the
/// element type, so the remaining values need no annotation. It is private to
/// this module and reachable from the macro's template without a caller import.
func singleton<T>(value: T) -> Vec<T> {
  let mut vector: Vec<T> = Vec::new();
  vector.push(value);
  vector
}

/// Creates a vector from a list of values.
///
/// `vec![]` creates an empty vector; the element type then comes from the place
/// the vector is used. With one or more values the type is inferred from the
/// first value. A trailing comma is accepted, and the values may themselves be
/// `vec!` calls. Every value is evaluated once, in source order.
public macro vec -> expr {
  () => { Vec::new() };
  ($head:expr $(, $tail:expr)* $(,)?) => {
    {
      let mut vector = singleton($head);
      $(vector.push($tail);)*
      vector
    }
  }
}
