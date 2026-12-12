module ptr;

use option::Option;

/// A non-null pointer to `T`.
///
/// `NonNull<T>` stores a `*raw mut T` whose data word is never null. The field
/// is private, so the only ways to create a value are `new`, which rejects null,
/// and `new_unchecked`, whose caller must establish the non-null contract.
///
/// The wrapper does not own its pointee: copying it copies the pointer, it
/// never allocates, it runs no destructor, and it creates no checked loan. The
/// pointee's alignment, initialization, lifetime, and aliasing remain the
/// caller's responsibility at every unchecked access.
///
/// `T` may be `?Sized`. The stored pointer keeps the thin representation for a
/// sized pointee and the two-word representation for `str`, a slice, or a trait
/// object. `NonNull<T>` is `Copy` for every `T`, including those unsized
/// pointees.
///
/// `NonNull` opts into owning unsizing through `CoerceUnsized`. The
/// implementation only authorizes the nested pointer field of an owning wrapper;
/// the compiler still proves the structural plan. `NonNull` itself owns nothing
/// and runs no destructor.
///
/// `NonNull` removes only the null obligation. It does not promise that the
/// pointee is valid, and it does not provide niche layout for
/// `Option<NonNull<T>>`.
public struct NonNull<T: ?Sized> {
  pointer: *raw mut T,
}

impl<T: ?Sized> Copy for NonNull<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<NonNull<U>> for NonNull<T> {}

impl<T: ?Sized> NonNull<T> {
  /// Wraps `pointer` when it is non-null.
  ///
  /// Returns `Option::None` for a null data word. This is the checked
  /// constructor; it does not validate alignment, initialization, provenance,
  /// or lifetime.
  public func new(pointer: *raw mut T) -> Option<NonNull<T>> {
    if pointer.is_null() {
      Option::None
    } else {
      Option::Some(NonNull { pointer: pointer })
    }
  }

  /// Wraps `pointer` without checking it.
  ///
  /// # Safety
  ///
  /// `pointer` must be non-null. The caller remains responsible for alignment,
  /// initialization, provenance, lifetime, and aliasing at every use.
  public unsafe func new_unchecked(pointer: *raw mut T) -> NonNull<T> {
    NonNull { pointer: pointer }
  }

  /// Returns the stored raw pointer.
  ///
  /// The pointer is non-null and keeps the source pointee's thin or fat shape.
  /// Returning it does not create a loan and does not change ownership.
  public func as_ptr(self: NonNull<T>) -> *raw mut T {
    self.pointer
  }

  /// Returns a shared view of the pointee.
  ///
  /// # Safety
  ///
  /// The pointee must be aligned, initialized, inside a live allocation for the
  /// whole use of the returned view, and free of any conflicting exclusive
  /// access. For `str`, the bytes must be valid UTF-8. The returned view carries
  /// no owner loan, so the caller must keep the pointee alive.
  public unsafe func as_ref(self: *NonNull<T>) -> *T {
    let pointer = (*self).pointer;
    unsafe { raw_view(pointer as *raw T) }
  }

  /// Returns an exclusive view of the pointee.
  ///
  /// # Safety
  ///
  /// The pointee must be aligned, initialized, inside a live allocation for the
  /// whole use of the returned view, and free of any other live access. The
  /// caller must not create another view or use the `NonNull` as an alias while
  /// the returned exclusive view is live. For `str`, writes must preserve valid
  /// UTF-8.
  public unsafe func as_mut(self: *mut NonNull<T>) -> *mut T {
    let pointer = (*self).pointer;
    unsafe { raw_view(pointer) }
  }
}

/// Drops the value behind `pointer` in place.
///
/// The function runs the value's destructor and drop glue, including the
/// destructors of fields and elements. It does not move the value, deallocate
/// its storage, or clear the bytes: the caller must treat the pointee as
/// uninitialized afterwards. For a type with no destructor the operation has no
/// effect.
///
/// # Safety
///
/// `pointer` must be non-null, aligned, initialized, and valid for reads and
/// writes for the whole call. The pointee must not be accessed through another
/// alias while this exclusive reference is live. After the call, the value must
/// not be read, moved, or dropped again unless it is reinitialized first.
///
/// `T` may be `?Sized`. Slices and custom DSTs drop every tail element, `str`
/// drops only the prefix and the container destructor, and a trait object or
/// `dyn` tail dispatches through its vtable. The pointer is evaluated once and
/// its metadata word is preserved for the whole drop glue.
public unsafe func drop_in_place<T: ?Sized>(pointer: *mut T) {
  unsafe { __drop_in_place(pointer); }
}

impl<'a, T: ?Sized> Deref<'a> for *'a T {
  /// A checked shared reference is its own canonical dereference target.
  type Target = T;
  func deref(self: **'a T) -> *'a T {
    *self
  }
}

impl<'a, T: ?Sized> Deref<'a> for *mut 'a T {
  /// An exclusive reference also provides shared access to its target.
  type Target = T;
  func deref(self: **mut 'a T) -> *'a T {
    &**self
  }
}

impl<'a, T: ?Sized> DerefMut<'a> for *mut 'a T {
  /// Returns the exclusive view stored in the checked reference.
  ///
  /// `owned_view` attaches the loan to the reference value, exactly as
  /// `Box::as_mut` does: the reference keeps the pointee alive, and the
  /// returned view cannot outlive it.
  func deref_mut(self: *mut 'a *mut 'a T) -> *mut 'a T {
    unsafe { owned_view(*self, *self as *raw mut T) }
  }
}
