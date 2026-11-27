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
involved. `NonNull<T>` also opts into the compiler-owned `CoerceUnsized`
marker, so `NonNull<T>` converts to `NonNull<U>` when `T` owning-unsizes to
`U`; `Box` uses that nested proof for its single pointer field. The raw-pointer
guide covers the safety contract in
[`../raw-pointers.md#non-null-pointers`](../raw-pointers.md#non-null-pointers).

## `Deref` implementations

`core::ptr` supplies the canonical checked-reference implementations of the
compiler-provided protocols:

```seal
impl<T: ?Sized> Deref for *T {
  type Target = T;
  func deref(self: **T) -> *T { *self }
}

impl<T: ?Sized> Deref for *mut T {
  type Target = T;
  func deref(self: **mut T) -> *T { &**self }
}

impl<T: ?Sized> DerefMut for *mut T {
  func deref_mut(self: *mut *mut T) -> *mut T { unsafe { owned_view(*self, *self as *raw mut T) } }
}
```

`Target` is the pointee for both pointer kinds, so a thin, slice, string, trait
object, or custom-DST reference keeps its shape. The mutable implementation
returns an `owned_view` tied to the checked reference: the view keeps the
pointee borrowed and cannot outlive it. Ordinary reference projection peels the
checked-reference layer without a call; these implementations matter for
`Deref` bounds, explicit `.deref()`/`.deref_mut()` calls, and generic code that
names the protocol. The full ownership, autoderef, and coercion contract is in
[`../deref.md`](../deref.md).

## Raw length and data

The raw pointer methods `len` and `data` read the metadata word without
requiring an owner loan. They are available on the pointer, not on `NonNull`,
but `NonNull::as_ptr` preserves both words, so the same operations work after
the wrapper is opened.

`len` requires `Length` metadata. It returns the element count for a slice and
the byte count for `str`. A custom DST whose tail is a slice or `str` returns
the same word recursively through its tail. A thin pointer, a vtable-metadata
pointer, and a `dyn` tail report `E3075`; the vtable is never read as a length.

```seal
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

func words(value: *raw SliceBox<[i32]>) -> usize {
  value.len()
}
```

`data` returns a thin pointer with the same mutability and drops the metadata.
The result is the element pointer for a slice, `*raw u8`/`*raw mut u8` for
`str`, and `*raw ()`/`*raw mut ()` for a trait object or a custom DST. A custom
DST has no nameable element type, so the unit pointee is the only honest thin
type; reconstructing the original pointer from that address and a separately
kept length is the caller's responsibility. The raw-pointer guide has the full
contract in [`../raw-pointers.md#7-fat-pointers-strings-slices-trait-objects-and-custom-dsts`](../raw-pointers.md#7-fat-pointers-strings-slices-trait-objects-and-custom-dsts).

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
The pointer may name a bare `str`, a slice, a trait object, or a custom DST; the
metadata word is preserved through the call and drives the tail drop.
