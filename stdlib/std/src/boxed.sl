//! The owning pointer to one value, sized or unsized.
//!
//! `Box<T, A>` stores the only pointer to a `T` allocated through the backend
//! `A`. For a sized `T` the allocation uses `Layout::new::<T>()`; for a slice,
//! `str`, or trait object it uses a layout derived from the pointer metadata.
//! The block holds one initialized value and is released exactly once when the
//! box is dropped or consumed by `into_inner`. The allocator is stored with the
//! pointer, so a custom backend keeps its policy and state for the whole
//! lifetime of the box.
//!
//! A box owns its value, not a second copy of it. Moving the box moves the
//! pointer and the allocator state; it does not allocate, copy the pointee, or
//! run a destructor. Cloning would need to allocate a new value, so `Box` is not
//! `Copy` and has no implicit clone.
//!
//! `T` may be `?Sized`. `Box<[T]>`, `Box<str>`, and `Box<dyn Trait>` are produced
//! by coercing a concrete box, by `copy_from_slice`, or by `from_str`. The
//! pointer field keeps its thin or fat shape, and drop reads the metadata to
//! recover the size and alignment used at allocation.
//!
//! `as_ref` and `as_mut` are the safe views. They are built on `owned_view`, so
//! the returned reference carries the box's loan exactly like any other
//! reference: the box cannot be moved or dropped while the view is live, and a
//! view of a local box cannot escape. `as_ptr` and `as_mut_ptr` expose the raw
//! address without a loan; dereferencing either remains `unsafe` and the caller
//! must keep the box alive.
//!
//! `Box` implements `Deref` and `DerefMut`, so `*boxed` borrows the value and
//! `*boxed = value` writes it; the explicit `as_ref`/`as_mut` methods remain
//! available.
//!
//! The default allocator is `Global`, so `Box<i32>` means
//! `Box<i32, Global>`. Allocation is fallible: `new`, `new_in`,
//! `copy_from_slice`, `copy_from_slice_in`, `from_str`, and `from_str_in` return
//! `Result<_, AllocError>` and never abort on an allocation failure. This
//! matches the rest of `std::alloc`, where allocation failure is a value.
module boxed;

use alloc::AllocError;
use alloc::Allocator;
use alloc::Global;
use alloc::Layout;
use core::borrow::Borrow;
use core::clone::Clone;
use core::convert::AsMut;
use core::convert::AsRef;
use core::mem::forget;
use core::mem::ManuallyDrop;
use core::result::Result;
use core::ptr::drop_in_place;
use core::ptr::NonNull;

/// An owning pointer to one value allocated through `A`.
///
/// The fields are private: the pointer is non-null, initialized, and aligned
/// for `T`, and the allocator is the exact backend that created it. The box
/// releases that block exactly once with the layout that created it.
public struct Box<T: ?Sized, A = Global> {
  pointer: NonNull<T>,
  allocator: ManuallyDrop<A>,
}

/// The owning wrapper opts into unsizing through the ordinary marker. The
/// changed field is `pointer`; `NonNull` supplies its nested proof, and the
/// allocator sibling is copied unchanged.
impl<T: ?Sized, U: ?Sized, A> CoerceUnsized<Box<U, A>> for Box<T, A> {}

impl<T> Box<T> {
  /// Allocates one `T` on the global heap.
  ///
  /// Returns `AllocError` without writing or leaking the value when the
  /// allocation fails. On success the box owns the new value.
  public func new(value: T) -> Result<Box<T>, AllocError> {
    Box::<T>::new_in(value, Global {})
  }
}

impl<T: ?Sized> Box<T> {
  /// Consumes the box and returns the address of its value without releasing
  /// the allocation.
  ///
  /// The allocation is leaked on purpose: no destructor for `T` runs and no
  /// deallocation happens. The caller must eventually rebuild an owning box
  /// with `from_raw`, or release the block through `Global` with the exact
  /// layout that created it. A slice or trait-object pointer keeps its metadata
  /// word. This operation is only available for the global allocator; a custom
  /// allocator needs its state to release the block, so it has no raw-owner
  /// conversion here.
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
  /// to a live block created by `Global` with the exact layout that created it.
  /// The block must not be owned by another box or released by any other path.
  /// For an unsized `T`, the metadata word must describe the same allocation
  /// and length or vtable. After the call, this box is the unique owner and
  /// releases the block on drop.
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

  /// Moves the value out of the box and releases the allocation.
  ///
  /// The value is not dropped early: it is returned to the caller with the
  /// ordinary ownership rules. The allocator is dropped exactly once after the
  /// block is released. `T` is sized because an unsized value cannot be
  /// returned by value; use `as_ref`, `as_mut`, `into_raw`, or drop for a
  /// `Box<str>`, `Box<[T]>`, or `Box<dyn Trait>`.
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

impl<T: ?Sized, A: Allocator> Box<T, A> {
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
  /// Dereferencing it is `unsafe`. A slice or trait-object pointer keeps its
  /// metadata word.
  public func as_ptr(self: *Box<T, A>) -> *raw T {
    (*self).pointer.as_ptr() as *raw T
  }

  /// Returns the raw mutable address of the value.
  ///
  /// The pointer carries no loan. It stays valid while the allocation is live;
  /// it becomes invalid after the box is dropped or consumed by `into_inner`.
  /// Dereferencing it is `unsafe`. A slice or trait-object pointer keeps its
  /// metadata word.
  public func as_mut_ptr(self: *mut Box<T, A>) -> *raw mut T {
    (*self).pointer.as_ptr()
  }
}

impl<T: Copy, A: Allocator> Box<[T], A> {
  /// Copies a slice into a new box through `allocator`.
  ///
  /// The destination is an independent allocation with `values.len()`
  /// elements. The source remains usable and the allocator is moved into the
  /// box. Returns `AllocError` for an unrepresentable array layout or a
  /// backend allocation failure; the source is unchanged on failure.
  public func copy_from_slice_in(
    values: *[T],
    allocator: A,
  ) -> Result<Box<[T], A>, AllocError> {
    let length = values.len();
    let layout = match Layout::array::<T>(length) {
      Result::Ok(layout) => layout,
      Result::Err(_) => {
        return Result::Err(AllocError {});
      }
    };
    let mut allocator = allocator;
    match unsafe { allocator.allocate(layout) } {
      Result::Ok(pointer) => {
        let destination = pointer as *raw mut T;
        if length != 0 && size_of::<T>() != 0 {
          let source = (values as *raw [T]).data();
          unsafe { destination.copy_nonoverlapping(source, length); }
        }
        let slice = unsafe { destination.with_len(length) };
        Result::Ok(Box {
          pointer: unsafe { NonNull::new_unchecked(slice) },
          allocator: ManuallyDrop::new(allocator),
        })
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl<T: Copy> Box<[T]> {
  /// Copies a slice into a new global box.
  ///
  /// This is `copy_from_slice_in(values, Global {})`. The source remains
  /// usable. Use `Box::new(array)` and owning unsizing when the elements are
  /// not `Copy` and should be moved from an array.
  public func copy_from_slice(values: *[T]) -> Result<Box<[T]>, AllocError> {
    Box::<[T]>::copy_from_slice_in(values, Global {})
  }
}

impl<A: Allocator> Box<str, A> {
  /// Copies UTF-8 text into a new box through `allocator`.
  ///
  /// The box owns an independent byte block with the same length and bytes as
  /// `text`. The source remains usable, and the allocator is moved into the
  /// box. Returns `AllocError` for an unrepresentable byte layout or a backend
  /// allocation failure; the source is unchanged on failure.
  public func from_str_in(text: *str, allocator: A) -> Result<Box<str, A>, AllocError> {
    let length = text.len();
    let layout = match Layout::array::<u8>(length) {
      Result::Ok(layout) => layout,
      Result::Err(_) => {
        return Result::Err(AllocError {});
      }
    };
    let mut allocator = allocator;
    match unsafe { allocator.allocate(layout) } {
      Result::Ok(pointer) => {
        if length != 0 {
          let source = (text as *raw str).data();
          unsafe { pointer.copy_nonoverlapping(source, length); }
        }
        let bytes = unsafe { pointer.with_len(length) };
        let string = unsafe { bytes.as_str() };
        Result::Ok(Box {
          pointer: unsafe { NonNull::new_unchecked(string) },
          allocator: ManuallyDrop::new(allocator),
        })
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl Box<str> {
  /// Copies UTF-8 text into a new global box.
  ///
  /// This is `from_str_in(text, Global {})`. The source remains usable.
  public func from_str(text: *str) -> Result<Box<str>, AllocError> {
    Box::<str>::from_str_in(text, Global {})
  }
}

impl<'a, T: ?Sized, A: Allocator> Deref<'a> for Box<T, A> {
  /// Returns the canonical shared view of the boxed value.
  type Target = T;
  func deref(self: *'a Box<T, A>) -> *'a T {
    self.as_ref()
  }
}

impl<'a, T: ?Sized, A: Allocator> DerefMut<'a> for Box<T, A> {
  /// Returns the canonical exclusive view of the boxed value.
  func deref_mut(self: *mut 'a Box<T, A>) -> *mut 'a T {
    self.as_mut()
  }
}

/// Clones the value into a fresh allocation from the same backend.
///
/// The block must be new: two boxes may never release one allocation, and the
/// allocator policy belongs to the allocation, not to the pointer. Only a sized
/// `T` can be cloned, because a clone must allocate a value of known size.
impl<T: Clone, A: Allocator + Clone> Clone for Box<T, A> {
  func clone(self: *Box<T, A>) -> Box<T, A> {
    let view = (*self).as_ref();
    let value = (*view).clone();
    let wrapper = (*self).allocator.clone();
    let allocator = wrapper.into_inner();
    match Box::<T, A>::new_in(value, allocator) {
      Result::Ok(copy) => copy,
      Result::Err(_) => panic("Box clone could not allocate"),
    }
  }
}

impl<T: ?Sized, A: Allocator> Drop for Box<T, A> {
  /// Drops the value in place, releases its block with its metadata-derived
  /// layout, and then drops the allocator.
  func drop(self: *mut Box<T, A>) {
    let pointer = (*self).pointer.as_ptr();
    let layout = layout_of(pointer);
    unsafe { drop_in_place(raw_view(pointer)); }
    let mut allocator = unsafe { (*self).allocator.take() };
    unsafe { allocator.deallocate(data_address(pointer), layout); }
  }
}

/// Reads the layout of a live pointee from its pointer metadata. The layout of
/// an initialized value is always valid, so the error branch is an internal
/// invariant rather than a recoverable condition.
func layout_of<T: ?Sized>(pointer: *raw mut T) -> Layout {
  match Layout::from_size_align(size_of_val(pointer), align_of_val(pointer)) {
    Result::Ok(layout) => layout,
    Result::Err(_) => panic("a live Box pointee must have a valid layout"),
  }
}

/// Discards the metadata word for `Allocator::deallocate`. A relaxed `T` may be
/// thin or fat, and `data()` requires concrete metadata, so the data address is
/// recovered through the documented provenance-exposing query. The allocation
/// itself is still the live block owned by the box.
func data_address<T: ?Sized>(pointer: *raw mut T) -> *raw mut u8 {
  pointer.expose_addr() as *raw mut u8
}

impl<T: ?Sized, A: Allocator> AsRef<T> for Box<T, A> {
  /// Returns the safe shared view backed by the box's loan.
  func as_ref(self: *Box<T, A>) -> *T {
    self.as_ref()
  }
}

impl<T: ?Sized, A: Allocator> AsMut<T> for Box<T, A> {
  /// Returns the safe exclusive view backed by the box's loan.
  func as_mut(self: *mut Box<T, A>) -> *mut T {
    self.as_mut()
  }
}

impl<'a, T: ?Sized, A: Allocator> Borrow<'a, T> for Box<T, A> {
  /// Borrows the boxed value with the box's key behavior.
  func borrow(self: *'a Box<T, A>) -> *'a T {
    self.as_ref()
  }
}
