# Allocation

Heap allocation is hosted-only and explicit. A package reaches the allocator
as `std::alloc` only in `stdlib = "std"` mode; `core`, `--no-stdlib`, and a
`runtime = "none"` target have no allocation module to import. Nothing in the
language allocates implicitly, and the allocator does not special-case `?`:
fallible allocation results are ordinary `Result` values, so they propagate with
`?` or are matched explicitly.

`std::alloc` has four surfaces:

- `Layout` and `LayoutError` validate a size and alignment before any call
  reaches the runtime. `Layout::new::<T>()` is infallible; `Layout::array` uses
  checked multiplication; `from_size_align` rejects a zero or non-power-of-two
  alignment and a rounded size above the portable maximum object size.
- `alloc`, `alloc_zeroed`, `realloc`, and `dealloc` are `unsafe` raw functions.
  They return `Result<_, AllocError>` (except `dealloc`) and never turn `NULL`
  into a successful pointer. `realloc` requires `new_size > 0`, preserves the
  prefix and alignment, and leaves the old block valid when it fails.
  `dealloc` accepts the exact layout that created the current pointer and is a
  no-op for a null pointer or zero size.
- `Allocator` is the unsafe backend contract for callers and containers that
  need to be generic over the source of memory. It uses the same validated
  `Layout` and `AllocError` vocabulary as the global functions and provides
  allocation, reallocation, and release.
- `RawBuffer` is the safe, non-`Copy` owner of one untyped block. It stores the
  exact layout, preserves its bytes and layout on a failed resize, and releases
  the block exactly once on `drop`. `as_ptr` exposes a raw pointer, so every
  dereference remains `unsafe`, and the pointer is invalid after `resize`,
  `drop`, or moving the owner.

```seal
use std::alloc::Layout;
use std::alloc::RawBuffer;

func main() -> i32 {
  let layout = match Layout::from_size_align(8, 8) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 1;
    }
  };
  let mut buffer = match RawBuffer::new(layout) {
    Result::Ok(buffer) => buffer,
    Result::Err(_) => {
      return 2;
    }
  };

  unsafe { *buffer.as_ptr() = 7; }
  match buffer.resize(16) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      return 3;
    }
  }
  unsafe {
    if *buffer.as_ptr() != 7 {
      return 4;
    }
  }

  drop(buffer);
  0
}
```

A zero-size `alloc` returns the runtime's non-null dangling pointer, which must
never be dereferenced; `RawBuffer` normalizes an empty block to a null pointer
with capacity zero. The two forms are intentionally different: the raw
functions mirror the runtime ABI, while the owner presents a clearer empty
value. Neither form permits passing a Seal block to C `free`; the matching
`dealloc` or `RawBuffer::drop` is the only release path. `RawBuffer` owns bytes,
not typed values, so it exposes no safe typed view and no container. The hosted
`std::boxed::Box<T: ?Sized, A = Global>` is the typed owner for one sized or
unsized value: it dispatches through `Allocator`, stores the backend with the
pointer, derives an unsized layout from pointer metadata, and uses `owned_view`
for `as_ref`/`as_mut`, so safe callers never reconstruct a typed view. The
growable `std::vec::Vec<T, A = Global>` is the owned sequence built on the same
allocator and view primitives, and `std::string::String<A = Global>` is the
owned UTF-8 string built on that vector. See [`boxed.md`](boxed.md),
[`vec.md`](vec.md), and [`string.md`](string.md) for the owning contracts.

### `Layout` reference

| Operation | Contract |
|-----------|----------|
| `Layout::new::<T>()` | Infallible layout of one `T`: `size_of::<T>()` and `align_of::<T>()`. |
| `Layout::from_size_align(size, align)` | Validates a byte size and alignment; returns `LayoutError` instead of panicking. |
| `Layout::array::<T>(count)` | Layout of `count` consecutive `T` values; the element multiplication is checked first, so a zero-sized element can repeat without overflow. |
| `size(self: Layout) -> usize` | The byte size stored in the layout. |
| `align(self: Layout) -> usize` | The alignment stored in the layout. |

`Layout` is `Copy` and owns no memory. A layout is valid only when its
alignment is non-zero and a power of two, and its size rounded up to that
alignment fits in `isize::MAX`. `LayoutError` has exactly two variants:
`AlignmentNotPowerOfTwo` for the zero or non-power-of-two case, and
`SizeOverflow` for a size that exceeds the limit (including the checked
multiplication in `array`).

### `RawBuffer` reference

| Operation | Contract |
|-----------|----------|
| `empty()` | Null pointer, zero capacity, and a zero-size layout with alignment one. |
| `new(layout)` | Allocates one uninitialized block; a zero-size layout returns an empty buffer and a failure returns `AllocError` without changing state. |
| `layout(self: *RawBuffer) -> Layout` | The exact layout of the current block; an empty buffer keeps the last alignment, or one after `empty()`. |
| `capacity(self: *RawBuffer) -> usize` | The byte size of the current block. |
| `as_ptr(self: *RawBuffer) -> *raw mut u8` | Null when empty; otherwise aligned and valid for `capacity()` bytes. Invalid after `resize`, `drop`, or moving the owner. |
| `resize(self: *mut RawBuffer, new_size) -> Result<(), AllocError>` | Preserves the alignment and the first `min(old_size, new_size)` bytes; zero releases the block, and a failed resize leaves the old block intact. |

`AllocError` is a zero-sized marker: allocation failure is an ordinary value,
never a panic, an abort, or a null pointer presented as success.

### `Allocator`

`Allocator` names a memory backend. A container or helper can receive the
backend as a generic parameter instead of calling the global heap directly:

```seal
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;

func allocate<A: Allocator>(
  allocator: *mut A,
  layout: Layout,
) -> Result<*raw mut u8, AllocError> {
  unsafe { allocator.allocate(layout) }
}

func grow<A: Allocator>(
  allocator: *mut A,
  pointer: *raw mut u8,
  old_layout: Layout,
  new_layout: Layout,
) -> Result<*raw mut u8, AllocError> {
  unsafe { allocator.reallocate(pointer, old_layout, new_layout) }
}
```

Every method is `unsafe`. `allocate` returns a non-null pointer aligned to
`layout.align()` and valid for `layout.size()` bytes, or `AllocError` without
touching a live block. A zero-size layout returns a non-null, aligned dangling
pointer that must never be dereferenced. `deallocate` releases a block from the
same allocator with the exact layout that created it; releasing a zero-size
allocation is a no-op.

`reallocate` resizes a live block. The default implementation allocates the new
layout, copies the first `min(old_size, new_size)` bytes, and releases the old
block only after the allocation succeeds, so a failed resize leaves the old
block live and unchanged. A backend may override it to resize in place. A
grown tail is uninitialized, a zero-size new layout releases the old block and
returns a non-null, aligned dangling pointer, and a zero-size old layout
allocates, copies nothing, and releases the previous allocation as a no-op.
The alignment may change; a backend that cannot resize in place falls back to
the copy path. When both layouts are identical and non-zero, the default
implementation returns the existing block without allocating.

An implementation must not panic, abort, or return a null pointer as a
successful allocation.

[`examples/064_allocator.sl`](../../../examples/064_allocator.sl) implements a
counting allocator and a refusing allocator, then exercises both through a
generic `A: Allocator` helper. The trait does not replace the global functions
above: it is the extension point for owning containers and for allocators with
different policies.

### `Global`

`Global` is the standard zero-sized backend over the runtime system heap. It
forwards `allocate` to `alloc` and `deallocate` to `dealloc`. Its `reallocate`
calls the runtime `realloc` when the alignment is unchanged and both layouts
have a non-zero size, so a grow or shrink may resize in place; a zero size or a
different alignment uses the portable allocate-copy-release path. It therefore
has the same alignment, allocation-failure, and zero-size behavior as the raw
functions while fitting the generic `Allocator` contract:

```seal
use std::alloc::Allocator;
use std::alloc::Global;
use std::alloc::Layout;

let mut global = Global {};
let layout = Layout::new::<u64>();
match unsafe { global.allocate(layout) } {
  Result::Ok(pointer) => unsafe { global.deallocate(pointer, layout); },
  Result::Err(_) => {}
}
```

`Global` carries no state, so `size_of::<Global>()` is zero. A generic function
with `A: Allocator` can receive `Global` and another backend through the same
signature. The backend does not change the ownership obligations of the caller:
the returned block is still released exactly once with its creating layout.

### `TestAllocator`

`TestAllocator` is a deterministic testing backend. Successful allocations use
the runtime heap, but the configured failure happens before the heap is touched,
so failure paths do not depend on host memory pressure.

```seal
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;

let mut allocator = TestAllocator::failing_after(1);
let layout = Layout::new::<u64>();
let first = unsafe { allocator.allocate(layout) };
let second = unsafe { allocator.allocate(layout) };

// `first` is `Ok`; `second` is `Err`. The first block is still live and must
// be released with its original layout.
match first {
  Result::Ok(pointer) => unsafe { allocator.deallocate(pointer, layout); },
  Result::Err(_) => {}
}
match second {
  Result::Ok(_) => {}
  Result::Err(_) => {}
}
```

`TestAllocator::new()` never injects a failure. `failing_after(n)` allows `n`
successful allocations and then fails every later attempt; `failing_after(0)`
fails the first allocation. The accessors `attempts`, `allocations`,
`deallocations`, `failures`, and `live_blocks` expose the accounting.
`reallocate` uses the default copy path, so a successful resize counts the
replacement allocation and the release of the old block; a failed resize counts
one attempt and one failure and leaves the old block live. Zero-size
allocations consume the same attempt budget and still return a non-null aligned
dangling pointer. [`examples/066_test_allocator.sl`](../../../examples/066_test_allocator.sl)
is the runnable tour.
