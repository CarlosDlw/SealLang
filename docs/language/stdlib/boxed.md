# Box

`std::boxed::Box<T, A = Global>` is the owning pointer to one sized value. It
allocates through the backend `A`, stores the value with `Layout::new::<T>()`,
and releases the block exactly once when the box is dropped or consumed. The
default argument makes `Box<i32>` mean `Box<i32, Global>`.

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

Allocation is fallible. `new` and `new_in` return `Result<_, AllocError>`, just
like the rest of `std::alloc`; they never abort on an allocation failure. A
failed constructor drops the value it received and leaves no block behind.

## Methods

| Method | Behavior |
|--------|----------|
| `Box::new(value)` | Allocates one `T` through `Global`. |
| `Box::new_in(value, allocator)` | Allocates one `T` through `A` and stores the backend in the box. |
| `as_ref(self: *Box<T, A>) -> *T` | Shared view with the box's loan. |
| `as_mut(self: *mut Box<T, A>) -> *mut T` | Exclusive view with the box's loan. |
| `as_ptr(self: *Box<T, A>) -> *raw T` | Raw shared address, with no loan. |
| `as_mut_ptr(self: *mut Box<T, A>) -> *raw mut T` | Raw mutable address, with no loan. |
| `into_inner(self: Box<T, A>) -> T` | Moves the value out and releases the block. |
| `into_raw(self: Box<T>) -> *raw mut T` | Leaks the allocation and returns its address; `Global` only. |
| `leak(self: Box<T>) -> *mut T` | Leaks the value and returns a checked mutable view; `Global` only. |
| `Box::from_raw(pointer)` | `unsafe` reconstruction from a `Global` address. |

`as_ref` and `as_mut` are the safe accessors. They call `owned_view` internally,
so the returned reference carries the box's loan: the box cannot be moved or
dropped while the view is live, two exclusive views conflict, and a view of a
local box cannot escape. A view of a borrowed box can be returned, in which case
the caller's loan is propagated.

`as_ptr` and `as_mut_ptr` are safe address observations without a loan. The
address stays valid while the allocation is live and becomes invalid after the
box is dropped or consumed by `into_inner`. Dereferencing either pointer
remains `unsafe`.

`into_inner` moves the value out before releasing the block. It does not run the
value's destructor early: the returned value follows ordinary ownership rules
and is dropped by its new owner. The allocator is dropped exactly once after the
block is released.

## Drop order

Dropping a box:

1. runs `drop_in_place` on the stored value, including recursive drop glue;
2. releases the block with `Allocator::deallocate` and the exact creating
   layout;
3. drops the allocator state.

`into_inner` performs the same release and allocator drop, but moves the value
to the caller instead of dropping it. `leak` and `into_raw` deliberately skip
the value and block cleanup.

## Raw ownership

`into_raw` and `leak` are available only for `Box<T>` with the default `Global`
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

`Box::from_raw` is `unsafe`. The pointer must be non-null, aligned, initialized
as `T`, and refer to a live block created by `Global` with
`Layout::new::<T>()`. The block must not be owned by another box or released by
any other path.

`leak` returns a checked `*mut T` instead of an ordinary owned reference. The
value and allocation live for the rest of the process; their destructors never
run.

## Zero-sized values

`Box<()>` and other zero-sized payloads use a zero-size `Layout`. The allocator
still receives the allocate/deallocate pair and must return its documented
non-null aligned dangling pointer. No payload bytes are read for a zero-sized
value.

## Current limits

- `Box` stores a sized `T`. The DST forms `Box<[T]>`, `Box<str>`, and
  `Box<dyn Trait>` are item 26 in the project order; the custom DST work now
  provides their layout, pointer-metadata, unsizing, and drop foundation, but
  the owning box surface itself is not part of this feature. `drop_in_place`
  already accepts unsized pointees, and `Layout::new::<T>()` keeps its sized
  requirement because a DST layout needs a runtime metadata word.
- `Box` implements `Deref` and `DerefMut`, with `Target = T`. `*boxed` reads
  the value and `*boxed = value` writes it; `as_ref`/`as_mut` remain available
  when an explicit view is clearer.
- There is no `into_raw_with_allocator`, `from_raw_in`, `allocator` accessor, or
  raw conversion for custom backends. Adding them requires a raw-owner design
  that carries the allocator state.
- `Box` has no `Default`, `Clone`, comparison, hashing, or formatting
  implementations. Those depend on the corresponding traits and on an
  allocation policy for `Default`.
- `new` is fallible. There is no infallible constructor with an OOM
  panic/abort policy.

[`examples/068_box.sl`](../../../examples/068_box.sl) is the runnable tour, and
[`examples/stdlib/tests/boxed.sl`](../../../examples/stdlib/tests/boxed.sl)
covers the default and custom allocators, safe views, extraction, destructor
order, allocation failure, raw ownership, leak, zero-sized payloads, raw
pointers, nesting, and the default type argument.
