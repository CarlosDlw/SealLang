# ffi

`std::ffi` bridges Seal strings to C's NUL-terminated convention and to native
operating-system string data. It provides four types:

- `CStr` is a borrowed, `Copy` view of a byte sequence that ends in exactly one
  zero byte. Its content may be empty, but the terminator is always part of the
  stored view, so its length is known without a scan.
- `CString<A = Global>` owns a Seal allocation whose bytes end in exactly one
  zero and contain no earlier zero. It can be handed to a `const char *`
  parameter and is released by Seal's `Drop`, never by C `free`.
- `OsStr` is a borrowed, `Copy` view of native operating-system string bytes:
  arbitrary bytes on Unix and canonical WTF-8 on Windows.
- `OsString<A = Global>` owns native OS string bytes. It is the lossless
  storage behind `std::path::Path`/`PathBuf`.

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

## Operating-system strings

`OsStr` and `OsString<A = Global>` preserve the bytes the operating system uses
for paths and names. They do not require UTF-8 and never replace or normalize
bytes during storage.

### Representation and invariants

| Target | Stored bytes | Safe validation |
|--------|--------------|-----------------|
| Unix | Any raw byte sequence, including non-UTF-8 bytes | Every sequence is accepted. |
| Windows | Canonical WTF-8: UTF-8 plus unpaired UTF-16 surrogates encoded as three-byte sequences; a high/low surrogate pair is encoded as one four-byte UTF-8 scalar, never as two separate three-byte sequences | Malformed UTF-8 and non-canonical surrogate pairs are rejected with `OsStringError::InvalidEncoding`. |

A zero byte is allowed in `OsStr` and `OsString` in memory, just as it is valid
in a C string buffer before construction. Filesystem operations reject it with
`ErrorKind::INVALID_INPUT` before making a system call. `OsStr` is `Copy` and
holds a copied slice descriptor; `OsString` owns a `Vec<u8, A>`. Moving an
`OsString` moves its allocation and does not copy bytes.

### `OsStr`

| Constructor / accessor | Result |
|------------------------|--------|
| `OsStr::from_str(value: *str)` | Borrows UTF-8 text; valid on every target, never fails. |
| `OsStr::from_bytes(bytes: *[u8])` | Validated view; `Result<OsStr, OsStringError>`. |
| `unsafe OsStr::from_bytes_unchecked(bytes: *[u8])` | No validation; on Windows the caller must guarantee canonical WTF-8. |
| `len()` / `is_empty()` | Byte length / emptiness. |
| `as_bytes()` | Borrowed native bytes. |
| `to_str()` | `Result<*str, Utf8Error>`; fails for non-UTF-8 bytes and for encoded unpaired surrogates. |
| `to_string_lossy()` / `to_string_lossy_in<A>(allocator)` | Replaces invalid sequences with U+FFFD; returns `Result<String, TryReserveError>`. |
| `to_os_string()` / `to_os_string_in<A>(allocator)` | Copies the bytes into an owned `OsString`; returns `Result<OsString, TryReserveError>`. |

`OsStr` implements `Copy`, `PartialEq`, `Eq`, `Hash`, `Format<Human>`, and
`Format<Developer>`. Equality compares native bytes. Hashing feeds the bytes
followed by `0xffu8`, matching the terminator convention used by `String` and
`*str`. Human formatting renders lossy text; developer formatting renders it
with debug quoting. Both reject the zero, alternate, plus, and space format
flags and report `ValueKind::Text`. Formatting allocation failure becomes
`FmtError::WriteFailed`.

### `OsString`

Global constructors:

| Constructor | Result |
|-------------|--------|
| `OsString::new()` | Empty value without allocating. |
| `with_capacity(capacity)` | Preallocates; panics with `OsString capacity allocation failed` at the caller's source location on overflow/allocation failure. |
| `try_with_capacity(capacity)` | Fallible preallocation; returns `Result<OsString, TryReserveError>`. |
| `from_str(value: *str)` | Copies UTF-8 bytes; returns `Result<OsString, TryReserveError>`. |
| `from_bytes(value: *[u8])` | Validates before allocating; returns `Result<OsString, OsStringError>`. |
| `from_vec(bytes: Vec<u8>)` | Consumes a byte vector after validating its representation; returns `Result<OsString, OsStringError>`. An invalid vector is dropped, not returned in the error. |
| `from_os_str(value: *OsStr)` | Copies a borrowed value; returns `Result<OsString, TryReserveError>`. |

The allocator-parameterized forms take `allocator: A` and have the same
contracts: `new_in`, `try_with_capacity_in`, `from_str_in`, `from_bytes_in`,
`from_os_str_in`, and `from_vec_in`. Validation happens before allocation, so
rejected bytes allocate nothing.

Accessors and conversions:

| Method | Result |
|--------|--------|
| `len()` / `is_empty()` | Byte length / emptiness. |
| `as_bytes()` | Borrowed native bytes. |
| `as_os_str()` | Borrowed `OsStr` view tied to this `OsString`. |
| `to_str()` | `Result<*str, Utf8Error>`; validates UTF-8. |
| `to_string_lossy()` / `to_string_lossy_in<B>(allocator)` | Lossy conversion; the global form returns `String`, the allocator form `String<B>`. |
| `into_bytes()` | Consumes the value and returns its `Vec<u8, A>`. |
| `into_string()` | Validates UTF-8 and returns `Result<String<A>, OsIntoStringError<A>>`. On failure the error carries the original `OsString<A>` and the `Utf8Error`. |

Mutation:

| Method | Behavior |
|--------|----------|
| `push(value: *str)` | Appends UTF-8 bytes; returns `Result<(), TryReserveError>`. |
| `push_os_str(value: *OsStr)` | Validates input and combined result; returns `Result<(), OsStringError>`. On Windows, joining a high surrogate and a low surrogate into a non-canonical pair fails with `InvalidEncoding`; the value is unchanged. Allocation failure leaves the value unchanged. |
| `push_bytes(bytes: *[u8])` | Validates native bytes and the combined result with the same rules as `push_os_str`. |
| `clear()` | Removes every byte while keeping the allocation. |

`OsIntoStringError<A>` has `utf8_error() -> Utf8Error` and
`into_os_string() -> OsString<A>`.

`OsString` and `OsString<A: Allocator>` implement `Default` (empty global
string), `PartialEq`, `Eq`, `Hash` (through `OsStr`), `Format<Human>`, and
`Format<Developer>`; `Clone` is implemented for `A: Allocator + Clone` and
copies into an independent allocation. Formatting uses lossy text or debug
quoting with the same flag restrictions as `OsStr`.

```seal
use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;

func round_trip() -> bool {
  let mut value = match OsString::from_str("report") {
    Result::Ok(value) => value,
    Result::Err(_) => { return false; }
  };
  match value.push(".txt") {
    Result::Ok(_) => {}
    Result::Err(_) => { return false; }
  }
  let view = value.as_os_str();
  let path = Path::from_os_str(&view);
  path.file_name().is_some()
}
```

## Errors

| Type | Meaning |
|------|---------|
| `NulError` | An interior zero at `position()`. The copying constructors borrow the input, so the bytes stay with the caller. |
| `FromBytesWithNulError` | `NotNulTerminated` for an empty slice or a missing final zero; `InteriorNul(position)` for an earlier zero. |
| `FromVecWithNulError<A>` | The same two cases for an owned buffer; both variants carry the buffer back. |
| `IntoStringError<A>` | Invalid UTF-8; carries the original `CString` and the `Utf8Error`. |
| `CStringError` | `InteriorNul(NulError)` or `Allocation(TryReserveError)` for the total copying constructors. |
| `OsStringError` | `InvalidEncoding` for bytes that are not valid for the target OS string encoding (Windows only; Unix accepts every byte sequence), or `Allocation(TryReserveError)` for an allocation failure in `from_bytes`/`push_os_str`/`push_bytes`. |
| `OsIntoStringError<A>` | Invalid UTF-8 in `OsString::into_string`; carries `utf8_error()` and `into_os_string()` so the original allocation is preserved. |

All seven error types implement `Format<Human>`, `Format<Developer>`, and
[`core::error::Error`](error.md). `NulError` formats its position, the two
buffer errors distinguish a missing terminator from an interior zero, and the
UTF-8 errors delegate to the shared `Utf8Error` text (for example
`invalid UTF-8 at byte 1` in human mode). `CStringError`, `OsStringError`, and
`TryReserveError` carry their allocation error through the same contract.

## Conversions

| From | To | How |
|------|----|-----|
| `*str` | `CString` | `CString::new` (copies, rejects interior zeros); `TryFrom<*str>` |
| `*[u8]` | `CString` | `CString::from_bytes`; `TryFrom<*[u8]>` |
| `Vec<u8>` (terminated) | `CString` | `CString::from_vec_with_nul` (adopts, never allocates); `TryFrom<Vec<u8, A>>` |
| `FromVecWithNulError<A>` | `Vec<u8, A>` | recovery `From` impl preserves the buffer and allocator |
| `IntoStringError<A>` | `CString<A>` | recovery `From` impl preserves the original C string |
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
| `*str` | `OsStr` | `OsStr::from_str` (borrow) |
| `*[u8]` | `OsStr` | `OsStr::from_bytes` (checked) or `unsafe OsStr::from_bytes_unchecked` |
| `OsStr` | `OsString` | `OsString::from_os_str` / `OsStr::to_os_string` (copy) |
| `*str` | `OsString` | `OsString::from_str` (copy); `TryFrom<*str>` |
| `*[u8]` | `OsString` | `OsString::from_bytes` (validated copy); `TryFrom<*[u8]>` |
| `Vec<u8>` | `OsString` | `OsString::from_vec` (adopt after validation); `TryFrom<Vec<u8, A>>` |
| `OsString` | `OsStr` | `as_os_str` (borrow) |
| `OsString` | `*str` | `to_str` (borrow, validated) |
| `OsString` | `String` | `into_string` (validated) or `to_string_lossy` (lossy copy); `TryFrom<OsString<A>>` |
| `OsIntoStringError<A>` | `OsString<A>` | recovery `From` impl preserves the original OS string |
| `OsString` | `Vec<u8>` | `into_bytes` (adopt) |
| `OsString` | `PathBuf` | `PathBuf::from_os_string` (adopt) |
| `Path` | `OsStr` | `as_os_str` (borrow) |

`c"..."` remains a `*raw u8`; the type system does not mark it as terminated,
so the conversion to `CStr` is unsafe even though the literal is terminated by
construction.

The `TryFrom` rows are trait entry points over the constructors and do not
replace them: the inherent `new`, `from_bytes`, `from_vec_with_nul`, `from_str`,
`from_bytes`, and `into_string` methods remain the concrete API, including for
allocator selection. A failed trait conversion recovers the original allocation
through `from_vec_with_nul`'s error `Into<Vec<u8, A>>`, `IntoStringError`'s
`Into<CString<A>>`, and `OsIntoStringError::into_os_string`.

## Unsafe operations and panics

Six operations are unsafe: `CStr::from_ptr`, `CStr::from_ptr_with_limit`,
`CStr::from_bytes_with_nul_unchecked`,
`CString::from_vec_with_nul_unchecked`, `CString::from_raw`, and
`OsStr::from_bytes_unchecked`. Each documents the pointer, slice, encoding, or
ownership contract it relies on. Every other constructor, conversion, view,
scan, mutation, and allocation is safe.

Four operations can panic: `CStr::from_ptr` on a null pointer, the copying
`CString` constructors on allocation failure, `CString::into_raw` on a failed
shrink, and `OsString::with_capacity` on allocation failure. The panics report
the caller's source location. Everything else reports failure as a `Result` or
`Option`.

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
`CStr` and `CString`: every constructor, the bounded and unbounded scans, the
interior zero and missing terminator positions, UTF-8 validation, the lossy
conversion matrix, allocator failure and accounting, `into_string` recovery, the
raw ownership round trip, `CStr` loans, and C interop with `strlen`, `strcmp`,
`malloc`, and `free`. The stdlib example program prints through `puts` and
observes `getenv` through `CStr`.

[`examples/stdlib/tests/os_string.sl`](../../../examples/stdlib/tests/os_string.sl)
covers `OsStr` and `OsString`: constructors and accessors, NUL bytes in memory,
`into_string` recovery, lossy Unix conversion, mutation and clear,
clone/equality/hash/formatting, allocation failures through `TestAllocator`, and
a cfg-gated Windows encoding test. [`examples/stdlib/tests/path.sl`](../../../examples/stdlib/tests/path.sl)
exercises non-UTF-8 Unix `OsString` values through `Path`/`PathBuf`.
