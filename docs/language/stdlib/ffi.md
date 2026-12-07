# ffi

`std::ffi` bridges Seal strings and C's NUL-terminated convention. It provides
two types:

- `CStr` is a borrowed, `Copy` view of a byte sequence that ends in exactly one
  zero byte. Its content may be empty, but the terminator is always part of the
  stored view, so its length is known without a scan.
- `CString<A = Global>` owns a Seal allocation whose bytes end in exactly one
  zero and contain no earlier zero. It can be handed to a `const char *`
  parameter and is released by Seal's `Drop`, never by C `free`.

The C scalar names (`c_char`, `c_int`, `c_void`, `size_t`, `intptr_t`, and the
rest) are built-in and target-correct. They are not declared in this module and
need no import. The module declares no `extern` functions, so it does not
reserve a libc symbol name that a user program may declare.

```seal
use std::ffi::CString;

extern "c" {
  func puts(text: *raw u8) -> c_int;
}

func main() -> i32 {
  let text = match CString::new("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => { return 1; }
  };
  let _ = unsafe { puts(text.as_ptr()) };
  0
}
```

`CString` is not `Copy` and has no implicit clone: copying the buffer would
allocate. `CStr` is `Copy` because it is a read-only view.

## Representation and invariants

`CStr` stores a `*[u8]` whose last byte is zero and whose earlier bytes are not
zero. `len()` is the slice length minus one; `to_bytes` excludes the terminator
and `to_bytes_with_nul` includes it.

`CString<A>` stores a `Vec<u8, A>` with the same invariant. The field is
private and there is no `push`, `truncate`, `as_mut_vec`, or `as_mut_ptr`, so
every safe constructor preserves the representation. `as_ptr()` is valid for
`len() + 1` bytes for as long as the value is alive and not moved.

`CString` owns a **Seal** allocation. It is not a C heap allocation, so it must
never be passed to C `free`, and `CString` cannot adopt a `malloc` block.
`into_raw` and `from_raw` transfer the Seal block explicitly.

## `CStr`

`CStr` constructors:

| Constructor | Result |
|-------------|--------|
| `unsafe CStr::from_ptr(pointer)` | Scans to the first zero byte; panics on a null pointer. The caller guarantees the pointer is readable and terminated. |
| `unsafe CStr::from_ptr_with_limit(pointer, limit)` | Scans at most `limit` bytes; returns `Option::None` when no zero is found or `pointer` is null. The constructor for untrusted buffers. |
| `CStr::from_bytes_with_nul(bytes)` | Validates a slice; returns `FromBytesWithNulError`. The view borrows `bytes`. |
| `unsafe CStr::from_bytes_with_nul_unchecked(bytes)` | Adopts a slice without validating it. |
| `CStr::from_bytes_until_nul(bytes)` | Returns a view of the prefix through the first zero, or `None`; borrows `bytes`. |

Views and conversions:

| Method | Result |
|--------|--------|
| `len()` / `is_empty()` | Content length / emptiness, excluding the terminator. |
| `to_bytes()` / `to_bytes_with_nul()` | Content / full byte views, borrowed from the view. |
| `to_str()` | `Result<*str, Utf8Error>`; validates the content. |
| `to_string_lossy()` | `Result<String, TryReserveError>`; replaces each invalid sequence with U+FFFD. |
| `to_string_lossy_in(allocator)` | The same conversion through a custom allocator. |
| `as_ptr()` | `*raw u8` to the first content byte; the terminator follows the last content byte. |
| `as_c_char_ptr()` | The same pointer typed for a `const char *` prototype. |

The lossy conversion never loses input: a valid prefix is copied, each invalid
sequence becomes one U+FFFD, and an incomplete sequence at the end produces one
replacement character and ends the loop. Allocation failure is a value, not a
panic.

`from_ptr` panics when the pointer is null with the message
`CStr::from_ptr received a null pointer`, reported at the caller's source
location. The bounded constructor returns `None` instead.

## `CString`

`CString<A = Global>` constructors:

| Constructor | Result |
|-------------|--------|
| `CString::new(text)` | Copies a `*str`; returns `NulError` for an interior zero. Panics on allocation failure. |
| `CString::try_new(text)` | Total form; returns `CStringError`. |
| `CString::from_bytes(bytes)` | Copies arbitrary bytes; returns `NulError` for an interior zero. Panics on allocation failure. |
| `CString::try_from_bytes(bytes)` | Total form; returns `CStringError`. |
| `CString::from_c_str(value)` | Copies the content of a `CStr`; returns `TryReserveError`. |
| `CString::new_in(text, allocator)` | As `new`, through `A`; panics on allocation failure. |
| `CString::try_new_in(text, allocator)` | Total form through `A`. |
| `CString::from_bytes_in(bytes, allocator)` | As `from_bytes`, through `A`; panics on allocation failure. |
| `CString::try_from_bytes_in(bytes, allocator)` | Total form through `A`. |
| `CString::from_c_str_in(value, allocator)` | As `from_c_str`, through `A`. |
| `CString::from_vec_with_nul(bytes)` | Adopts an owned buffer that already ends in exactly one zero; never allocates. |
| `unsafe CString::from_vec_with_nul_unchecked(bytes)` | Adopts without validating. |

The copying constructors scan for an interior zero before allocating, so a
rejected input allocates nothing. The panicking forms report
`CString allocation failed` at the caller's source location; use the `try_*`
forms when allocation failure is a recoverable condition.

Views and conversions:

| Method | Result |
|--------|--------|
| `len()` / `is_empty()` | Content length / emptiness, excluding the terminator. |
| `as_bytes()` / `as_bytes_with_nul()` | Content / full views, borrowed from the `CString`. |
| `as_c_str()` | A `CStr` view, borrowed from the `CString`. |
| `to_str()` | `Result<*str, Utf8Error>`; validates the content. |
| `as_ptr()` / `as_c_char_ptr()` | Pointer to the first content byte, typed for C. |
| `into_bytes()` / `into_bytes_with_nul()` | Consumes the value; returns the content / full `Vec`. |
| `into_string()` | `Result<String<A>, IntoStringError<A>>`; validates and preserves the value on failure. |

`into_string` validates the content with `String::from_utf8`. On failure the
error carries the original `CString`, including its allocation, so the caller
can repair the bytes or use them as opaque data.

### Raw ownership

`into_raw` consumes a global `CString`, shrinks the buffer to exactly
`len() + 1` bytes, leaks it, and returns the data pointer. `from_raw` is the
only reclaim path: it scans the terminator, rebuilds the `Vec` with the exact
capacity, and returns the owning value. The pointer must come from `into_raw`
and must not be passed to C `free`.

```seal
use std::ffi::CString;

func round_trip() -> bool {
  let value = match CString::new("seal") {
    Result::Ok(value) => value,
    Result::Err(_) => { return false; }
  };
  let pointer = value.into_raw();
  let rebuilt = unsafe { CString::from_raw(pointer) };
  match rebuilt.into_string() {
    Result::Ok(text) => text.len() == 4,
    Result::Err(_) => false,
  }
}
```

`into_raw` panics with `CString into_raw could not shrink the allocation` when
the shrink fails; the panic reports the caller's source location. The normal
construction path already allocates exactly `len() + 1`, so the shrink is only
needed for a value adopted from a `Vec` with spare capacity.

## Errors

| Type | Meaning |
|------|---------|
| `NulError` | An interior zero at `position()`. The copying constructors borrow the input, so the bytes stay with the caller. |
| `FromBytesWithNulError` | `NotNulTerminated` for an empty slice or a missing final zero; `InteriorNul(position)` for an earlier zero. |
| `FromVecWithNulError<A>` | The same two cases for an owned buffer; both variants carry the buffer back. |
| `IntoStringError<A>` | Invalid UTF-8; carries the original `CString` and the `Utf8Error`. |
| `CStringError` | `InteriorNul(NulError)` or `Allocation(TryReserveError)` for the total copying constructors. |

## Conversions

| From | To | How |
|------|----|-----|
| `*str` | `CString` | `CString::new` (copies, rejects interior zeros) |
| `*[u8]` | `CString` | `CString::from_bytes` |
| `Vec<u8>` (terminated) | `CString` | `CString::from_vec_with_nul` (adopts, never allocates) |
| `CStr` | `CString` | `CString::from_c_str` (copies) |
| `CString` | `CStr` | `as_c_str` |
| `CString` | `*str` | `to_str` |
| `CString` | `String` | `into_string` |
| `CString` | `Vec<u8>` | `into_bytes` / `into_bytes_with_nul` |
| `CString` | `*raw u8` | `as_ptr` (borrow) or `into_raw` (ownership) |
| `CStr` | `*str` | `to_str` |
| `CStr` | `String` | `to_string_lossy` |
| `CStr` | `*[u8]` | `to_bytes` / `to_bytes_with_nul` |
| `CStr` | `*raw u8` | `as_ptr` |
| `*raw u8` | `CStr` | `unsafe CStr::from_ptr` |
| `*[u8]` | `CStr` | `from_bytes_with_nul` / `from_bytes_until_nul` |
| `c"..."` | `CStr` | `unsafe CStr::from_ptr(c"...")` |

`c"..."` remains a `*raw u8`; the type system does not mark it as terminated,
so the conversion to `CStr` is unsafe even though the literal is terminated by
construction.

## Unsafe operations and panics

Five operations are unsafe: `CStr::from_ptr`, `CStr::from_ptr_with_limit`,
`CStr::from_bytes_with_nul_unchecked`,
`CString::from_vec_with_nul_unchecked`, and `CString::from_raw`. Each documents
the pointer, slice, or ownership contract it relies on. Every other
constructor, conversion, view, scan, and allocation is safe.

Three operations can panic: `CStr::from_ptr` on a null pointer, the copying
`CString` constructors on allocation failure, and `CString::into_raw` on a
failed shrink. The panics report the caller's source location. Everything else
reports failure as a `Result` or `Option`.

## C interop

The intended shape is: build the buffer once, keep it alive for the call, and
observe C strings through a validated view.

```seal
use std::ffi::CStr;
use std::ffi::CString;

extern "c" {
  func puts(text: *raw u8) -> c_int;
  func getenv(name: *raw u8) -> *raw u8;
}

func main() -> i32 {
  let greeting = match CString::new("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => { return 1; }
  };
  let _ = unsafe { puts(greeting.as_ptr()) };

  let raw = unsafe { getenv(c"HOME") };
  if !raw.is_null() {
    let home = unsafe { CStr::from_ptr(raw) };
    match home.to_str() {
      Result::Ok(text) => {
        if text.len() == 0 { return 2; }
      }
      Result::Err(_) => { return 3; }
    }
  }
  0
}
```

The module itself never declares `strlen`, `strcmp`, or any other libc symbol;
a program that needs them declares them in its own `extern "c"` block. That
keeps the stdlib free of libc symbol dependencies and avoids a duplicate
declaration when a user program also declares the same function.

## Tests and examples

[`examples/stdlib/tests/ffi.sl`](../../../examples/stdlib/tests/ffi.sl) covers
both types: every constructor, the bounded and unbounded scans, the interior
zero and missing terminator positions, UTF-8 validation, the lossy conversion
matrix, allocator failure and accounting, `into_string` recovery, the raw
ownership round trip, `CStr` loans, and C interop with `strlen`, `strcmp`,
`malloc`, and `free`. The stdlib example program prints through `puts` and
observes `getenv` through `CStr`.
