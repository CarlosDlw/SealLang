# Pointer utilities

`core::ptr` declares `NonNull<T: ?Sized>`, a private-field wrapper around
`*raw mut T` whose data word is never null, and the unsafe
`drop_in_place<T: ?Sized>(pointer: *mut T)` operation. `std::ptr` re-exports the same
module, so both paths name the canonical declarations. Neither name is in the
prelude.

The safe constructor rejects null and returns an `Option`:

```seal
use std::ptr::NonNull;

func main() -> i32 {
  let mut value = 41;
  let mut pointer = match NonNull::new(&mut value as *raw mut i32) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 1;
    }
  };

  unsafe { *pointer.as_mut() = 42; }
  if value != 42 { return 2; }
  0
}
```

The complete surface is `new`, `new_unchecked`, `as_ptr`, `as_ref`, and
`as_mut`. `new` is safe; `new_unchecked` and the two view methods are
`unsafe func` operations. `as_ptr` returns the stored raw pointer, while
`as_ref` and `as_mut` use `raw_view` and therefore carry no owner loan. The
wrapper is `Copy` for every pointee, keeps the thin or fat pointer shape, never
owns the pointee, and runs no destructor. It removes only the null obligation:
alignment, initialization, lifetime, and aliasing remain the caller's contract.
`Option<NonNull<T>>` has no promised niche layout, and no allocation is
involved. The raw-pointer guide covers the safety contract in
[`../raw-pointers.md#non-null-pointers`](../raw-pointers.md#non-null-pointers).

## `drop_in_place`

`core::ptr::drop_in_place<T: ?Sized>(pointer: *mut T)` is an `unsafe func` that runs
the destructor and recursive drop glue of the initialized value behind
`pointer`. It does not move the value, deallocate storage, or clear bytes, so
the caller must treat the pointee as uninitialized afterwards:

```seal
use std::mem::forget;
use std::ptr::drop_in_place;

struct Token {
  value: i32,
}

impl Drop for Token {
  func drop(self: *mut Token) {
    // Release the resource here.
  }
}

func main() -> i32 {
  let mut token = Token { value: 42 };
  unsafe {
    drop_in_place(&mut token);
  }
  forget(token); // the storage was dropped in place above
  0
}
```

For a type with no destructor the call has no effect. For an aggregate, the
destructor runs first and then the fields or elements that need dropping. The
pointer must be non-null, aligned, initialized, valid for reads and writes, and
free of conflicting aliases for the call. After it returns, the value must not
be read, moved, or dropped again unless it is reinitialized.

`drop_in_place` differs from `mem::take` and `ManuallyDrop::take`: it consumes
no Seal owner and returns no value. It is the explicit operation for storage
whose owner has already been forgotten or is managed manually.

`T` may be unsized. For a slice, the elements drop in order after any prefix
fields; `str` keeps its bytes opaque and drops only the surrounding prefix and
container destructor. A trait object, or a DST whose tail is a trait object,
dispatches the tail destructor through vtable slot 0. A custom DST runs its own
destructor first, then drops its sized fields and finally its unsized tail with
the metadata preserved from the original pointer. A pointee with no destructor
and no droppable fields needs no glue, so the pointer is still evaluated exactly
once but no drop code runs.

`drop_in_place` accepts the unsized pointee directly; it does not construct a
`Box`, and `Layout::new::<T>()` keeps its own sized requirement for allocation.
