# Vec

`std::vec::Vec<T, A = Global>` is a contiguous, growable owner of `T` values.
It allocates through the backend `A`, stores the number of initialized
elements and the element capacity, and releases its block exactly once. The
default argument makes `Vec<i32>` mean `Vec<i32, Global>`. `Vec` is also
exported by the `std` prelude, so a hosted package can write `Vec` without an
import; `core` has no `Vec`.

```seal
func main() -> i32 {
  let mut values = Vec::<i32>::new();
  values.push(20);
  values.push(22);
  values[0] += 1;
  values[1] -= 1;

  let mut total = 0;
  for value in &values {
    total += *value;
  }
  total - 42
}
```

A vector owns its allocation and its initialized elements. Moving the vector
moves the pointer, length, capacity, and allocator state; it does not allocate,
copy elements, or run destructors. `Vec` is not `Copy` and has no implicit
clone.

## Representation and invariants

The private fields are a non-null pointer, a length, a capacity, and the
allocator. The allocation holds storage for `capacity` elements; only the first
`length` are initialized. The remaining capacity is available for growth.

- An empty vector with a non-zero-sized element has a non-null, aligned
  dangling pointer, zero length, and zero capacity.
- A zero-sized element never allocates. Its capacity is the largest `usize`,
  its pointer is the aligned dangling address, and every push only advances the
  length.
- A vector with capacity and no elements still owns its block and releases it on
  drop.
- A successful reservation preserves every initialized element and the
  allocation only grows through `Allocator::reallocate`.
- A failed reservation leaves the pointer, length, and capacity unchanged.
  Every initialized element stays live.

## Construction

The `Global` constructors are associated functions on `Vec<T>`. The `_in`
constructors take an allocator and return `Vec<T, A>`.

| Constructor | Result |
|-------------|--------|
| `Vec::<T>::new()` | Empty global vector; no allocation. |
| `with_capacity(capacity)` | Global vector with at least `capacity` slots; panics on failure. |
| `try_with_capacity(capacity)` | Fallible global equivalent; returns `TryReserveError`. |
| `from_slice(values)` | Global vector copying a `*[T]`; `T: Copy`. |
| `from_elem(value, count)` | Global vector with `count` copies of `value`; `T: Copy`. |
| `new_in(allocator)` | Empty vector through `A`; no allocation. |
| `with_capacity_in(capacity, allocator)` | Vector through `A`; panics on failure. |
| `try_with_capacity_in(capacity, allocator)` | Fallible form through `A`. |
| `from_slice_in(values, allocator)` | Copies a slice through `A`; `T: Copy`. |
| `from_elem_in(value, count, allocator)` | Copies `value` `count` times through `A`; `T: Copy`. |
| `split_off(at)` | Global vector with the tail from `at`; panics when `at > len()` or growth fails. |
| `try_split_off(at)` | Fallible global split; `self` is unchanged on failure. |
| `try_split_off_in(at, allocator)` | Splits the tail into a vector through `A`; `self` is unchanged on failure. |

`from_slice` and `from_elem` copy element bits, so they require `Copy`. Use
`push`/`extend_from_slice` with owned values when the element type is not
`Copy`.

`Vec::<T>::default()` is implemented for the global `Vec<T>` and is equivalent
to `new()`.

The `vec!` macro is the usual short form and is exported by the std prelude:

| Call | Expansion |
|------|-----------|
| `vec![]` | `Vec::new()`, typed by the place it is used |
| `vec![a]` | a one-element vector; the element type comes from `a` |
| `vec![a, b, c,]` | a vector of the values in order; the trailing comma is accepted |
| `vec![vec![1], vec![2]]` | nested calls, because each value is an expression |

Each value is evaluated once, in source order, before the vector is returned.
The macro's private binding and its helper are invisible to the caller, so a
local named `vector` in the caller's scope is unaffected. `vec![]` has no value
to infer from, so the element type must come from an annotation, a parameter,
or the return type:

```seal
let empty: Vec<i32> = vec![];
```

The definition lives in this module beside `Vec`, and its `Vec::new()` and
`push` calls resolve here rather than at the call site.

## Accessors

| Accessor | Behavior |
|----------|----------|
| `len(self: *Vec<T, A>)` | Number of initialized elements. |
| `capacity(self: *Vec<T, A>)` | Number of elements the current block can hold. |
| `is_empty(self: *Vec<T, A>)` | `len() == 0`. |
| `as_slice(self: *Vec<T, A>)` | Shared view of the initialized elements; borrows the vector. |
| `as_mut_slice(self: *mut Vec<T, A>)` | Exclusive view of the initialized elements; borrows the vector. |
| `as_ptr(self: *Vec<T, A>)` | Raw shared address, without a loan. |
| `as_mut_ptr(self: *mut Vec<T, A>)` | Raw mutable address, without a loan. |
| `spare_capacity_mut(self: *mut Vec<T, A>)` | Exclusive `*mut [MaybeUninit<T>]` over the uninitialized slots; borrows the vector. |

The slice views are the safe way to observe elements. They borrow the vector,
so moving, growing, shrinking, or dropping it cannot overlap a live view.
`as_ptr` and `as_mut_ptr` are address observations only; dereferencing them is
`unsafe`.

`spare_capacity_mut` exposes the slots beyond `len()`. Writing through it is
safe for `MaybeUninit<T>`; reading the slots is only valid after the caller has
initialized them and called `set_len`. The returned view carries the vector's
loan.

## Capacity growth and shrinking

| Operation | Contract |
|-----------|----------|
| `reserve(additional)` | Ensures room for `additional` more elements; panics on overflow or allocation failure. |
| `reserve_exact(additional)` | Same, requesting exactly the required capacity. |
| `try_reserve(additional)` | Fallible form. |
| `try_reserve_exact(additional)` | Fallible exact form. |
| `shrink_to(min_capacity)` | Shrinks to at least `max(len(), min_capacity)`; panics on failure. |
| `try_shrink_to(min_capacity)` | Fallible form of `shrink_to`. |
| `shrink_to_fit()` | Shrinks to the current length. |
| `try_shrink_to_fit()` | Fallible form of `shrink_to_fit`. |

The first non-zero capacity follows `initial_capacity`: 8 slots for a
one-byte element, 4 for elements up to 1 KiB, and 1 for larger elements.
Subsequent growth doubles the capacity, falling back to the exact requirement
when doubling or its layout would overflow. `grown_capacity` validates every
target with `Layout::array`, so a request that cannot form a layout becomes
`TryReserveError::CapacityOverflow` instead of wrapping.

A shrink to zero releases the block and restores the aligned dangling pointer.
A target at or above the current capacity is a no-op. Shrinking to a smaller
non-zero capacity reallocates through `Allocator::reallocate`; a failed shrink
preserves the old block and every element.

## Mutation

| Operation | Behavior |
|-----------|----------|
| `push(value)` | Appends one value, growing when full; panics on failure. |
| `try_push(value)` | Fallible append; on failure the value is dropped and the vector is unchanged. |
| `pop()` | Removes and returns the last value, or `Option::None`. |
| `insert(index, value)` | Inserts before `index`, shifting the tail right; panics when `index > len()` or growth fails. |
| `try_insert(index, value)` | Fallible insert; on failure the vector is unchanged and `value` is dropped. |
| `remove(index)` | Removes and returns `index`, shifting the tail left; panics when out of bounds. |
| `swap_remove(index)` | Removes `index` in O(1) by moving the last element into its place; does not preserve order. |
| `swap(left, right)` | Swaps two initialized elements in place. |
| `truncate(new_len)` | Drops every element after `new_len`; a larger length is a no-op. |
| `clear()` | Drops every element and leaves the capacity intact. |
| `append(other)` | Moves every element of `other` to the end and leaves `other` empty; panics on growth failure. |
| `try_append(other)` | Fallible append; on failure both vectors are unchanged. |
| `extend_from_slice(values)` | Copies a `*[T]` to the end; `T: Copy`; panics on growth failure. |
| `resize(new_len, value)` | Grows with copies of `value` or drops the removed tail; `T: Copy`. |
| `fill(value)` | Overwrites every element with `value`; `T: Copy`. |
| `reverse()` | Reverses the initialized elements in place. |
| `rotate_left(amount)` | Moves the first elements to the end; the amount wraps modulo the length. |
| `rotate_right(amount)` | Moves the last elements to the front; the amount wraps modulo the length. |
| `retain(keep)` | Keeps the elements for which `keep` returns `true`, preserving order; removed elements are dropped. |

`retain` passes an exclusive `*mut T` view of the current element to the
predicate. The predicate may inspect or modify the element; if it returns
`false`, the element is dropped. The operation is O(n) and does not allocate.

For a zero-sized element, `push` consumes the value without storing bytes and
the destructor runs when the vector drops that logical element. `insert`,
`remove`, `swap_remove`, `append`, `truncate`, and `retain` follow the same
length-based ownership rule.

## Lookup and splitting

| Operation | Result |
|-----------|--------|
| `first(self: *Vec<T, A>)` | `Option<*T>` for the first element. |
| `last(self: *Vec<T, A>)` | `Option<*T>` for the last element. |
| `first_mut(self: *mut Vec<T, A>)` | `Option<*mut T>` for the first element. |
| `last_mut(self: *mut Vec<T, A>)` | `Option<*mut T>` for the last element. |
| `get(self: *Vec<T, A>, index)` | `Option<*T>` with a bounds check. |
| `get_mut(self: *mut Vec<T, A>, index)` | `Option<*mut T>` with a bounds check. |
| `get_unchecked(self: *Vec<T, A>, index)` | Unsafe `*T` without a bounds check. |
| `get_unchecked_mut(self: *mut Vec<T, A>, index)` | Unsafe `*mut T` without a bounds check. |
| `split_at(self: *Vec<T, A>, index)` | `(*[T], *[T])` shared views before and after `index`; panics when `index > len()`. |

The returned views borrow the vector. `split_at` performs one bounds check and
returns two disjoint shared views; the index may be `0` or `len()`.

`Vec<T, A>` implements `Index<usize>` and `IndexMut<usize>` with `Output = T`,
so `values[index]` reads and writes an element and follows the same bounds
contract. It also implements `Deref`/`DerefMut` with `Target = [T]`, which lets
a `Vec` coerce to a slice view and reach slice methods through autoderef.

## Iteration

| Iterator | Item | Source |
|----------|------|--------|
| `Iter<T>` | `*T` | `iter()` on `*Vec<T, A>` or `&values`. |
| `IterMut<T>` | `*mut T` | `iter_mut()` on `*mut Vec<T, A>` or `&mut values`. |
| `IntoIter<T, A>` | `T` | `into_iter()` or `for value in values`. |

`Iter` and `IterMut` are non-allocating and borrow the vector through their
slice field. `IntoIter` owns the vector and moves one element out on each
`next`. The base `Iterator` protocol in Seal is a cursor, not Rust's
`Option`-based iterator: it declares `has_next(self: *Self) -> bool` and
`next(self: *mut Self) -> Item`. Every vector iterator also inherits the
default cursor methods `all`, `any`, `count`, `fold`, and `for_each`, plus
`find`, `find_map`, `position`, `last`, `nth`, and `reduce` when the core
`Option` type is available. A manual loop is:

```seal
let mut cursor = values.iter();
while cursor.has_next() {
  let item = cursor.next();
  // use *item
}
```

A `for` loop over `values`, `&values`, or `&mut values` uses the corresponding
`IntoIterator` implementation. The shared and mutable implementations are
provided for references to `Vec`; a reference is local to the package that
declares its pointee for the orphan rule.

`IntoIter` drops every element that was not moved out, then sets the wrapped
vector's length to zero so the vector releases the allocation and drops the
allocator without dropping an element twice. Dropping a partially consumed or
fully consumed iterator therefore runs each element destructor exactly once.

Mutable element views borrow the whole slice field. Two `IterMut::next` calls
cannot keep two exclusive element views alive at the same time, even when the
indices are disjoint. Use `get_mut`, `split_at`, or indexed access when
multiple mutable views are needed.

## Drop and allocator ownership

Dropping a vector:

1. runs `drop_in_place` on the initialized prefix, in order;
2. releases the block through `Allocator::deallocate` with the layout that
   created it, when the element is non-zero-sized and capacity is non-zero;
3. drops the allocator state once.

`clear` and `truncate` drop the removed elements but keep the block. `pop`,
`remove`, and `swap_remove` move one value to the caller, who owns its
destructor. `append` transfers source elements by copying their bits and
clearing the source length; the destination owns the destructors.

A custom allocator value is stored in the vector and moves with it. The `_in`
constructors and `try_split_off_in` accept it explicitly. `Vec` calls
`allocate`, `reallocate`, and `deallocate` only through the `Allocator` trait;
the `TestAllocator` can inject deterministic failures without changing any
element state.

## Raw ownership

`into_raw_parts(self: Vec<T>) -> (*raw mut T, usize, usize)` is available only
for the default `Global` backend. It returns the pointer, length, and capacity
and leaks the allocation; the caller must rebuild an owner or release the block
through `Global` with the exact layout.

`unsafe Vec::<T>::from_raw_parts(pointer, length, capacity)` rebuilds a global
vector. `unsafe Vec::<T, A>::from_raw_parts_in(pointer, length, capacity,
allocator)` rebuilds one through `A`. Both require a non-null, aligned,
initialized block with `length <= capacity`; the pointer, length, and capacity
must describe an allocation created with `Layout::array::<T>(capacity)`, and no
other owner may release it. The constructors panic on a null pointer or
`length > capacity` and leave the block to the caller in that failure case.

`unsafe set_len(self: *mut Vec<T, A>, new_len)` changes the initialized length
without dropping or initializing elements. `new_len` must not exceed the
capacity; the caller must initialize every element beyond the old length and
must drop every element removed by a shrink before the call.

## Errors and panics

`TryReserveError` has two variants:

- `CapacityOverflow`: the element count cannot form a valid `Layout`.
- `AllocationFailed`: the backend returned `AllocError`.

The fallible methods return the error and leave the vector unchanged.
`TryReserveError` implements `Format<Human>`, `Format<Developer>`, and
[`core::error::Error`](error.md); human formatting reports
`the requested capacity is too large` or `the allocator could not provide
memory`, while developer formatting names the variant. The convenience methods
panic with a stable message: `Vec capacity overflow` or `Vec allocation failed`. Bounds failures panic with an operation-specific
message such as `Vec insert index is out of bounds`, `Vec remove index is out of
bounds`, `Vec swap index is out of bounds`, `Vec split_at index is out of
bounds`, `Vec index is out of bounds`, or `Vec set_len exceeds capacity`.
Panics abort; Seal has no unwinding, so destructors run only when the program
explicitly drops values before panicking. Every public method in the panicking
tables carries `@track_caller`, so the report names the line that called it
rather than a line inside the library; indexing through `Index` keeps the library
position, because a trait implementation cannot take the attribute.

## Comparison and hashing

`Vec<T, A>` implements `PartialEq`, `Eq`, and `Hash` when `T` does, so a vector
of an owned type is itself a key type for `HashMap` and `HashSet`:

- `eq` compares the lengths and then the elements in order.
- `hash` writes the length and then every element, exactly as `*[T]` does, so a
  vector and the view of the same elements hash the same value.
- `==` and `!=` call the implementation, so `left == right` compares the
  elements. An array, a tuple, or a `*[T]` still compares structurally; see
  [`cmp.md`](cmp.md).

## Current limits

- `Vec` has no `Ord`, `PartialOrd`, `Display`, `Debug`, `Extend`, or
  `FromIterator` implementation. Those protocols are not shipped yet.
- The owned UTF-8 string is `std::string::String<A = Global>`, which stores a `Vec<u8, A>`; see [`string.md`](string.md).
- There is no `drain`, `splice`, `windows`, or `chunks` iterator.
- `IntoIter` is a cursor over one vector. It does not implement `DoubleEndedIterator`
  or `ExactSizeIterator` because those protocols are not part of the language.
- The two reference `IntoIterator` implementations rely on the compiler treating
  a reference to a local nominal type as local for the orphan rule.

## Coverage

[`examples/stdlib/tests/vec.sl`](../../../examples/stdlib/tests/vec.sl) covers
construction, growth, insertion and removal, copying constructors, resizing,
rotation, indexing, deref coercion, split views, split-off tails, spare
capacity, raw round trips, shrinking, custom allocator accounting,
deterministic allocation
failure, zero-sized elements, retain, and drop order. The stdlib prelude test
also proves that `Vec` is implicit in a hosted package.
