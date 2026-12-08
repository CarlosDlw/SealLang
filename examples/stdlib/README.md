# Standard library

This project selects `stdlib = "std"`. The `std` prelude puts `Default`,
`Option`, `Result`, `Vec`, and `String` in scope without an import, while enum
variants remain qualified:

```seal
func option_or(value: Option<i32>, fallback: i32) -> i32 {
  match value {
    Option::Some(inner) => inner,
    Option::None => fallback,
  }
}
```

`Option<T>` is `Copy` when `T` is `Copy`; a non-`Copy` payload makes the option
non-`Copy`, so passing it to a function moves it. `Result` is not `Copy`. Both
propagate with postfix `?`: `Option` into another `Option`, and `Result` into a
`Result` with the same error type. The explicit bridges are `Option::ok_or`,
`Result::map_err`, and `Result::ok`; there is no implicit error conversion.
`std::option::Option` and `core::option::Option` name the same type, and
`std::try_residual` re-exports the canonical residual markers.

`Option` also provides `as_ref`/`as_mut`, `is_some`/`is_none`,
`is_some_and`/`is_none_or`, `map`/`map_or`/`map_or_else`,
`and`/`and_then`, `or`/`or_else`/`xor`, `filter`, `zip`, `copied` (for
reference payloads with `T: Copy`), `unwrap`/`expect`,
`unwrap_or`/`unwrap_or_else`, and `get_or_insert`/`get_or_insert_with`/`insert`.
`Result` provides `as_ref`/`as_mut`, `is_ok`/`is_err`,
`is_ok_and`/`is_err_and`, `map`/`map_or`/`map_or_else`, `map_err`,
`and`/`and_then`, `or`/`or_else`, `ok`/`err`, `copied` (for reference payloads
with `T: Copy`), `unwrap`/`expect`, `unwrap_err`/`expect_err`, and
`unwrap_or`/`unwrap_or_else`. By-value methods consume the carrier; the
borrowing methods keep it usable, including with non-`Copy` payloads.

Borrowed strings live in `core::str`; `std::str` is a re-export of the same
module. Their indices are byte offsets, and the safe `get`/`slice` pair
validates UTF-8 boundaries. `core::str::from_utf8` (also reachable as
`std::str::from_utf8`) validates external bytes before producing a `*str`,
while `from_utf8_unchecked` is an `unsafe func` for already validated bytes.
The main program exercises the canonical `core::str` path.

Strings iterate, search, split, and trim without allocating. `for ch in text`
visits Unicode scalar values; `text.bytes()` visits the exact UTF-8 bytes; and
`text.char_indices()` reports byte offsets. Search uses Two-Way with a
worst-case `O(n + m)` bound, and `split`, `split_once`, `lines`,
`split_whitespace`, `trim`, `trim_start`, and `trim_end` are built on the same
borrowed views. `eq_ignore_ascii_case` folds only ASCII letters.

`std::string::String<A = Global>` is the owned, growable counterpart. It keeps
a `Vec<u8, A>` valid UTF-8, constructs from `*str` or a validated `Vec<u8, A>`,
and exposes `Deref<Target = str>` for read-only string methods. `push`, `pop`,
`insert`, `remove`, `truncate`, `clear`, and `split_off` preserve scalar
boundaries; `from_utf8` reports the first invalid position and returns the
original vector for repair. The `String` in the prelude is the default
`String<Global>`.

## Memory utilities

`core::mem` exposes `swap`, `replace`, `take`, `forget`, `ManuallyDrop<T>`, and
`MaybeUninit<T>`, and `std::mem` re-exports the same declarations. `swap`,
`replace`, and `take` move initialized values without running the removed
value's destructor; `take` writes `T::default()` and requires `T: Default`.
`forget` transfers ownership without running a destructor; `ManuallyDrop`
suppresses a wrapped value's destructor until an explicit extraction or drop;
and `MaybeUninit` stores possibly uninitialized bytes behind an `unsafe` proof
obligation. The tests cover these transfers with drop counters and a custom
`Default`, forget in locals, fields, branches, loops, closures, statics, and
constants, plus both wrappers' construction, extraction, copy, and drop rules.

## Non-null pointers

`core::ptr::NonNull<T>` and its `std::ptr` re-export wrap a `*raw mut T` whose
data word is never null. The safe constructor returns `Option`, the field is
private, and `as_ref`/`as_mut` are `unsafe` views built on `raw_view`. The
main program uses the checked constructor, writes through the exclusive view,
and verifies the shared view. The tests also cover null rejection,
`new_unchecked`, copying a non-`Copy` pointee, and string, slice, and
trait-object metadata.

`core::ptr::drop_in_place` runs a value's destructor and recursive drop glue
without deallocating its storage. The tests cover a direct destructor, array
elements, fields, a type without a destructor, and the canonical `core`/`std`
paths. They also cover slices, `str`, trait objects, custom DSTs with a prefix
and a tail, empty and zero-sized tails, and a dropless DST pointer evaluated
once.

## Allocation

`std::alloc` is the hosted allocation layer above the runtime heap. It exposes
validated `Layout` values, `AllocError`, the unsafe `alloc`, `alloc_zeroed`,
`realloc`, and `dealloc` functions, the unsafe `Allocator` backend contract,
the zero-sized `Global` backend, the deterministic `TestAllocator` backend, and
`RawBuffer`, the non-`Copy` owner of an untyped block. Allocation failure is returned as a value; `dealloc` requires
the exact layout that created the block, and a Seal block must never be passed
to C `free`.

The main program allocates a 16-byte `RawBuffer`, writes into it, grows it to
32 bytes while preserving the prefix and 8-byte alignment, and drops it. The
tests cover `Layout` validation, zero-size behavior, aligned and zeroed
allocation, reallocation growth and shrink, failure preservation, ownership
moves, repeated resize/drop loops, the `Allocator` contract through generic
bounds, custom state, zero-size allocation, and deterministic failure, the
`Global` backend through generic dispatch, alignment, and zero-size allocation,
and the `TestAllocator` failure budget and live-block accounting. `RawBuffer`
exposes only a raw pointer, so every pointer access in the tests stays inside
`unsafe`.

`std::boxed::Box<T: ?Sized, A = Global>` owns one value. `Box::new` uses the
global backend; `new_in` stores a custom allocator with the pointer.
`as_ref`/`as_mut` are safe views with the box's loan, while
`as_ptr`/`as_mut_ptr` expose raw addresses. `into_inner` moves a sized value out
and releases the block; the normal `Drop` path reads the pointer metadata,
drops the value in place, and then releases the block. `into_raw`, `leak`, and
`from_raw` cover the `Global` raw-owner round trip for sized and unsized
pointees. The main program exercises shared and exclusive views plus extraction,
and the tests cover the default and custom allocators, allocator destructors,
failure, zero-sized payloads, raw ownership, leak, raw addresses, nesting, the
default type argument, slice and string constructors, element drop order, and
unsized raw metadata.

## C strings

`std::ffi` bridges the two string conventions. `CStr` is a borrowed view of a
byte sequence that ends in exactly one zero byte; `CString<A = Global>` owns a
Seal allocation with the same representation. `CString::as_ptr` can be passed
to a `const char *` parameter, while the block must never be passed to C
`free`: `Drop` releases it, and `into_raw`/`from_raw` transfer the Seal block
explicitly. The module declares no libc symbols, so a program declares only
the functions it calls.

The main program builds a `CString`, prints it through `puts`, reads it back
through `as_c_str`, and observes `getenv` through `CStr`. The tests cover both
constructors, the bounded scan, every error variant, UTF-8 and lossy
conversion, allocator failure and accounting, raw ownership, and C interop
with `strlen`, `strcmp`, `malloc`, and `free`.

```console
$ seal run --bin stdlib --project .
$ echo $?
0
$ seal test --project .
```

The example's tests live in `tests/`; they cover `Some`, `None`, `Ok`, `Err`,
canonical propagation, the complete `Option` and `Result` method surface,
string ranges, UTF-8 validation, safe view construction, iteration, search,
splitting, Unicode whitespace trimming, ASCII case comparison, `mem` utilities,
`NonNull` construction and views, allocation layout validation, raw allocation
and reallocation, the `Allocator` contract, the `Global` backend, the
`TestAllocator` backend, `RawBuffer` ownership, `Box` views and ownership paths,
`CStr`/`CString` construction, views, errors, lossy conversion, raw ownership,
C interop, and drop behavior. `tests/string.sl` covers the owned `String` surface,
including UTF-8 error positions, scalar encoding and decoding, `Deref`, custom
allocator accounting, and deterministic allocation failure. The CLI integration
tests also assert that each extractor panics with its documented message and
status `101`.
