# Box

`std::boxed::Box<T: ?Sized, A = Global>` is the owning pointer to one value. It
allocates through the backend `A`, stores the value in one allocation, and
releases that block exactly once when the box is dropped or consumed. The
default argument makes `Box<i32>` mean `Box<i32, Global>`.

`T` may be sized or unsized. `Box<[T]>`, `Box<str>`, and `Box<dyn Trait>` keep a
fat pointer whose metadata word carries the slice length or vtable. The same
`Box` type owns every form; only the constructors and the operations that must
move a value by type differ.

```seal
use std::boxed::Box;

func main() -> i32 {
  let mut boxed = match Box::new(41) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 1;
    }
  };

  if *boxed.as_ref() != 41 {
    return 2;
  }
  unsafe { *boxed.as_mut() = 42; }
  if *boxed.as_ref() != 42 {
    return 3;
  }
  if boxed.into_inner() != 42 {
    return 4;
  }
  0
}
```

The box owns the value, not a second copy. Moving the box moves the pointer and
the allocator state; it does not allocate, copy the pointee, or run a
destructor. The allocator is stored with the owning pointer, so a custom backend
keeps its policy and state until the box releases the block and drops the
backend.

Allocation is fallible. `new`, `new_in`, `copy_from_slice`, `copy_from_slice_in`,
`from_str`, and `from_str_in` return `Result<_, AllocError>`, just like the rest
of `std::alloc`; they never abort on an allocation failure. A failed constructor
drops the value it received and leaves no block behind.

## Constructors and coercions

| Constructor | Result |
|-------------|--------|
| `Box::new(value)` | `Box<T>` through `Global`. `T` is sized. |
| `Box::new_in(value, allocator)` | `Box<T, A>` through `A`. `T` is sized. |
| `Box::<[T]>::copy_from_slice(values)` | `Box<[T]>` through `Global`; `T: Copy`. |
| `copy_from_slice_in(values, allocator)` | `Box<[T], A>` through `A`; `T: Copy`. |
| `Box::<str>::from_str(text)` | `Box<str>` through `Global`; copies the UTF-8 bytes. |
| `from_str_in(text, allocator)` | `Box<str, A>` through `A`; copies the UTF-8 bytes. |

An unsized box is also produced by owning unsizing. A `Box<[T; N]>` coerces to
`Box<[T]>`, and a `Box<Concrete>` coerces to `Box<dyn Trait>` when `Concrete`
implements the trait. `Box` implements `CoerceUnsized` for its pointer field, so
the data address is preserved and only the metadata word changes; the allocator
is copied unchanged.

```seal
let array = Box::new([10, 20, 30])?;
let slice: Box<[i32]> = array;

let object: Box<dyn Shape> = Box::new(Circle { radius: 2 })?;
```

Use `copy_from_slice` when the elements are `Copy` and the caller has a slice.
Use `Box::new(array)` plus the coercion when the elements are not `Copy` and
must be moved out of the array.

## Methods

| Method | Behavior |
|--------|----------|
| `as_ref(self: *Box<T, A>) -> *T` | Shared view with the box's loan. |
| `as_mut(self: *mut Box<T, A>) -> *mut T` | Exclusive view with the box's loan. |
| `as_ptr(self: *Box<T, A>) -> *raw T` | Raw shared address, with no loan. |
| `as_mut_ptr(self: *mut Box<T, A>) -> *raw mut T` | Raw mutable address, with no loan. |
| `into_inner(self: Box<T, A>) -> T` | Moves a sized value out and releases the block. |
| `into_raw(self: Box<T>) -> *raw mut T` | Leaks the allocation and returns its address; `Global` only. |
| `leak(self: Box<T>) -> *mut T` | Leaks the value and returns a checked mutable view; `Global` only. |
| `Box::from_raw(pointer)` | `unsafe` reconstruction from a `Global` address. |

`as_ref`, `as_mut`, `as_ptr`, `as_mut_ptr`, `into_raw`, `leak`, and `from_raw`
accept `T: ?Sized`. The pointer they produce or consume keeps the slice length
or vtable word. `into_inner` and the sized constructors require `T: Sized`,
because an unsized value cannot be moved or returned by value.

`as_ref` and `as_mut` are the safe accessors. They call `owned_view` internally,
so the returned reference carries the box's loan: the box cannot be moved or
dropped while the view is live, two exclusive views conflict, and a view of a
local box cannot escape. A view of a borrowed box can be returned, in which case
the caller's loan is propagated.

`as_ptr` and `as_mut_ptr` are safe address observations without a loan. The
address stays valid while the allocation is live and becomes invalid after the
box is dropped or consumed by `into_inner`. Dereferencing either pointer
remains `unsafe`.

`Box<T, A>` implements `Deref` and `DerefMut` with `Target = T`, for sized and
unsized `T`. `*boxed` borrows the value, `*boxed = value` writes it, and method
or field lookup autodereferences through the box. That includes intrinsic
`str` and slice methods: `Box<str>.len()`, `Box<str>.as_bytes()`, and
`Box<[T]>.len()` all reach the pointee through `Deref`.

## Drop order

Dropping a box:

1. reads `size_of_val` and `align_of_val` from the pointer metadata;
2. runs `drop_in_place` on the stored value, including recursive drop glue
   (every slice element, for `Box<[T]>`);
3. releases the block with `Allocator::deallocate` and the layout that created
   it;
4. drops the allocator state.

`into_inner` performs the same release and allocator drop, but moves a sized
value to the caller instead of dropping it. `leak` and `into_raw` deliberately
skip the value and block cleanup.

`size_of_val` and `align_of_val` recover the runtime layout without a separate
stored layout. The data address passed to `deallocate` is recovered with
`expose_addr`, because an unsized pointee cannot be cast to `*raw mut u8`; the
allocation is still the live block owned by the box.

## Raw ownership

`into_raw`, `leak`, and `from_raw` are available only for the default `Global`
backend. A custom allocator carries state needed to release the block, so there
is no raw-owner conversion that silently discards it.

```seal
use std::boxed::Box;

func main() -> i32 {
  let raw = match Box::new(7) {
    Result::Ok(boxed) => boxed.into_raw(),
    Result::Err(_) => {
      return 1;
    }
  };

  let rebuilt = unsafe { Box::from_raw(raw) };
  rebuilt.into_inner() - 7
}
```

The same round trip preserves unsized metadata:

```seal
let raw = copied_slice.into_raw();
let length = raw.len();
let rebuilt = unsafe { Box::from_raw(raw) };
```

`Box::from_raw` is `unsafe`. The pointer must be non-null, aligned, initialized
as `T`, and refer to a live block created by `Global` with the exact layout that
created it. For an unsized `T`, the metadata word must describe that allocation.
The block must not be owned by another box or released by any other path.

`leak` returns a checked `*mut T` instead of an ordinary owned reference. The
value and allocation live for the rest of the process; their destructors never
run.

## Empty and zero-sized values

`Box<()>` and other zero-sized payloads use a zero-size `Layout`. The allocator
still receives the allocate/deallocate pair and must return its documented
non-null aligned dangling pointer. No payload bytes are read for a zero-sized
value.

`Box<[T]>` with length zero and `Box<str>` with length zero follow the same
rule: one zero-size allocation, one matching release, and no element or byte
copy. A zero-sized slice element with a nonzero length also uses a zero-size
layout; its length comes from the metadata word, not from the allocation size.

## Current limits

- `Box` has no `Clone`, `Default`, comparison, hashing, or formatting
  implementations. Cloning would need an allocation policy, and the other traits
  depend on the corresponding protocol implementations.
- There is no `into_raw_with_allocator`, `from_raw_in`, or `allocator` accessor.
  Adding them requires a raw-owner design that carries allocator state.
- Trait-object upcasting (`Box<dyn Sub>` to `Box<dyn Super>`) is not supported;
  the coercion is concrete-to-trait-object only.
- `new` is fallible. There is no infallible constructor with an OOM panic/abort
  policy.
- `String` is the separate growable owner in [`string.md`](string.md); `Box`
  does not expose its growth API. The growable `Vec<T, A = Global>` lives in
  [`vec.md`](vec.md).

[`examples/076_box_dst.sl`](../../../examples/076_box_dst.sl) is the runnable
unsized tour. [`examples/068_box.sl`](../../../examples/068_box.sl) covers the
sized construction and raw-ownership paths.
[`examples/stdlib/tests/boxed.sl`](../../../examples/stdlib/tests/boxed.sl)
covers sized and unsized boxes, default and custom allocators, safe views,
extraction, destructor order, allocation failure, raw ownership, leak,
zero-sized and empty slices, string views, trait-object dispatch, and metadata
preservation across raw round trips.
