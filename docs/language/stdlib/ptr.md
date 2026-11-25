# Non-null pointers

`core::ptr` declares `NonNull<T: ?Sized>`, a private-field wrapper around
`*raw mut T` whose data word is never null. `std::ptr::NonNull` is the same
nominal type re-exported by the hosted package. The wrapper is not in the
prelude; import it explicitly from either path.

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
