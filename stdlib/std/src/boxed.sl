module boxed;

// The owning pointer to one sized value.
//
// `Box<T, A>` stores the only pointer to a `T` allocated through the backend
// `A`. The allocation uses `Layout::new::<T>()`, holds one initialized value,
// and is released exactly once when the box is dropped or consumed by
// `into_inner`. The allocator is stored with the pointer, so a custom backend
// keeps its policy and state for the whole lifetime of the box.
//
// A box owns its value, not a second copy of it. Moving the box moves the
// pointer and the allocator state; it does not allocate, copy the pointee, or
// run a destructor. Cloning would need to allocate a new value, so `Box` is not
// `Copy` and has no implicit clone.
//
// `as_ref` and `as_mut` are the safe views. They are built on `owned_view`, so
// the returned reference carries the box's loan exactly like any other
// reference: the box cannot be moved or dropped while the view is live, and a
// view of a local box cannot escape. `as_ptr` and `as_mut_ptr` expose the raw
// address without a loan; dereferencing either remains `unsafe` and the caller
// must keep the box alive.
//
// `T` is sized in this version. `Box<[T]>`, `Box<str>`, and `Box<dyn Trait>`
// need the owning DST surface, including constructors and block layouts built
// from pointer metadata, and are tracked separately. `Box` implements `Deref`
// and `DerefMut`, so `*boxed` borrows the value and `*boxed = value` writes it;
// the explicit `as_ref`/`as_mut` methods remain available.
//
// The default allocator is `Global`, so `Box<i32>` means
// `Box<i32, Global>`. Allocation is fallible: `new` and `new_in` return
// `Result<_, AllocError>` and never abort on an allocation failure. This
// matches the rest of `std::alloc`, where allocation failure is a value.

use alloc::AllocError;
use alloc::Allocator;
use alloc::Global;
use alloc::Layout;
use core::mem::forget;
use core::mem::ManuallyDrop;
use core::result::Result;
use core::ptr::drop_in_place;
use core::ptr::NonNull;

/// An owning pointer to one sized value allocated through `A`.
///
/// The fields are private: the pointer is non-null, initialized, and aligned
/// for `T`, and the allocator is the exact backend that created it. The box
/// releases that block exactly once with the layout that created it.
public struct Box<T, A = Global> {
  pointer: NonNull<T>,
  allocator: ManuallyDrop<A>,
}

impl<T> Box<T> {
  /// Allocates one `T` on the global heap.
  ///
  /// Returns `AllocError` without writing or leaking the value when the
  /// allocation fails. On success the box owns the new value.
  public func new(value: T) -> Result<Box<T>, AllocError> {
    Box::<T>::new_in(value, Global {})
  }

  /// Consumes the box and returns the address of its value without releasing
  /// the allocation.
  ///
  /// The allocation is leaked on purpose: no destructor for `T` runs and no
  /// deallocation happens. The caller must eventually rebuild an owning box
  /// with `from_raw`, or release the block through `Global` with the exact
  /// layout `Layout::new::<T>()`. This operation is only available for the
  /// global allocator; a custom allocator needs its state to release the
  /// block, so it has no raw-owner conversion here.
  public func into_raw(self: Box<T>) -> *raw mut T {
    let pointer = self.pointer.as_ptr();
    forget(self);
    pointer
  }

  /// Consumes the box and returns a mutable view of a deliberately leaked
  /// value.
  ///
  /// The allocation and the value live for the rest of the process; their
  /// destructors never run. The returned view is checked by the ordinary
  /// reference rules, but dereferencing a pointer still requires `unsafe`.
  public func leak(self: Box<T>) -> *mut T {
    let pointer = self.pointer.as_ptr();
    forget(self);
    unsafe { raw_view(pointer) }
  }

  /// Rebuilds a box from an address previously returned by `into_raw` or
  /// `leak`.
  ///
  /// # Safety
  ///
  /// `pointer` must be non-null, aligned, initialized as a `T`, and must refer
  /// to a live block created by `Global` with `Layout::new::<T>()`. The block
  /// must not be owned by another box or released by any other path. After the
  /// call, this box is the unique owner and releases the block on drop.
  public unsafe func from_raw(pointer: *raw mut T) -> Box<T> {
    Box {
      pointer: unsafe { NonNull::new_unchecked(pointer) },
      allocator: ManuallyDrop::new(Global {}),
    }
  }
}

impl<T, A: Allocator> Box<T, A> {
  /// Allocates one `T` through `allocator`.
  ///
  /// The allocator is moved into the box on success. On failure it is dropped
  /// with the value, and no block or box is created.
  public func new_in(value: T, allocator: A) -> Result<Box<T, A>, AllocError> {
    let layout = Layout::new::<T>();
    let mut allocator = allocator;
    match unsafe { allocator.allocate(layout) } {
      Result::Ok(pointer) => {
        let typed = pointer as *raw mut T;
        unsafe { typed.write(value); }
        Result::Ok(Box {
          pointer: unsafe { NonNull::new_unchecked(typed) },
          allocator: ManuallyDrop::new(allocator),
        })
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Returns a shared view of the value.
  ///
  /// The view borrows the box, so the box cannot be moved, dropped, or
  /// exclusively borrowed while the view is live. A view of a local box cannot
  /// escape; a view of a borrowed box propagates the caller's loan.
  public func as_ref(self: *Box<T, A>) -> *T {
    unsafe { owned_view(*self, (*self).pointer.as_ptr() as *raw T) }
  }

  /// Returns an exclusive view of the value.
  ///
  /// The view borrows the box exclusively. No other view, move, or drop of the
  /// box may overlap the returned reference's loan.
  public func as_mut(self: *mut Box<T, A>) -> *mut T {
    unsafe { owned_view(*self, (*self).pointer.as_ptr()) }
  }

  /// Returns the raw shared address of the value.
  ///
  /// The pointer carries no loan. It stays valid while the allocation is live;
  /// it becomes invalid after the box is dropped or consumed by `into_inner`.
  /// Dereferencing it is `unsafe`.
  public func as_ptr(self: *Box<T, A>) -> *raw T {
    (*self).pointer.as_ptr() as *raw T
  }

  /// Returns the raw mutable address of the value.
  ///
  /// The pointer carries no loan. It stays valid while the allocation is live;
  /// it becomes invalid after the box is dropped or consumed by `into_inner`.
  /// Dereferencing it is `unsafe`.
  public func as_mut_ptr(self: *mut Box<T, A>) -> *raw mut T {
    (*self).pointer.as_ptr()
  }

  /// Moves the value out of the box and releases the allocation.
  ///
  /// The value is not dropped early: it is returned to the caller with the
  /// ordinary ownership rules. The allocator is dropped exactly once after the
  /// block is released.
  public func into_inner(self: Box<T, A>) -> T {
    let pointer = self.pointer.as_ptr();
    let value = unsafe { pointer.read() };
    let mut this = self;
    {
      let mut allocator = unsafe { this.allocator.take() };
      unsafe { allocator.deallocate(pointer as *raw mut u8, Layout::new::<T>()); }
    };
    forget(this);
    value
  }
}

impl<T, A: Allocator> Deref for Box<T, A> {
  /// Returns the canonical shared view of the boxed value.
  type Target = T;
  func deref(self: *Box<T, A>) -> *T {
    self.as_ref()
  }
}

impl<T, A: Allocator> DerefMut for Box<T, A> {
  /// Returns the canonical exclusive view of the boxed value.
  func deref_mut(self: *mut Box<T, A>) -> *mut T {
    self.as_mut()
  }
}

impl<T, A: Allocator> Drop for Box<T, A> {
  /// Drops the value in place, releases its block, and then drops the
  /// allocator.
  func drop(self: *mut Box<T, A>) {
    let pointer = (*self).pointer.as_ptr();
    unsafe { drop_in_place(raw_view(pointer)); }
    let mut allocator = unsafe { (*self).allocator.take() };
    unsafe { allocator.deallocate(pointer as *raw mut u8, Layout::new::<T>()); }
  }
}
