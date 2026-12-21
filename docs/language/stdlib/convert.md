# `core::convert`

Value, reference, view, and fallible conversions.

```seal
use core::convert::From;
use core::convert::Into;

struct Port {
  number: u16,
}

impl From<u16> for Port {
  func from(number: u16) -> Port {
    Port { number: number }
  }
}

let port = Port::from(80);
let same: Port = 443u16.into();
assert(port.number == 80);
assert(same.number == 443);
```

The module defines three pairs of contracts. [`From`] and [`Into`] transfer or
build a value of another type infallibly. [`TryFrom`] and [`TryInto`] report a
typed error when the destination cannot represent the input. [`AsRef`] and
[`AsMut`] lend a shared or exclusive view of a value without taking ownership.

## Traits

```seal
public trait From<T> {
  func from(value: T) -> Self;
}

public trait Into<T> {
  func into(self: Self) -> T;
}

public trait TryFrom<T> {
  type Error;
  func try_from(value: T) -> Result<Self, Self::Error>;
}

public trait TryInto<T> {
  type Error;
  func try_into(self: Self) -> Result<T, Self::Error>;
}

public trait AsRef<T: ?Sized> {
  func as_ref(self: *Self) -> *T;
}

public trait AsMut<T: ?Sized> {
  func as_mut(self: *mut Self) -> *mut T;
}
```

`From` and `Into` must be infallible and preserve the meaning of the input. A
conversion that can reject a value returns a `Result` through `TryFrom` or
`TryInto` instead. `AsRef` and `AsMut` are cheap view conversions: they borrow
the owner, do not allocate, and must keep the owner's invariants valid while
the view is used.

`T` is `?Sized` for `AsRef` and `AsMut`, so an owned container can lend an
unsized view such as `str`, `[T]`, or `OsStr`. The same relaxed parameter rule
applies to any user trait whose parameter is declared `?Sized`; a trait parameter
without `?Sized` still rejects an unsized argument.

## Blanket implementations

The module provides four implementations over every matching type:

```seal
impl<T> From<T> for T {
  func from(value: T) -> T {
    value
  }
}

impl<T, U: From<T>> Into<U> for T {
  func into(self: T) -> U {
    U::from(self)
  }
}

impl<T, U: Into<T>> TryFrom<U> for T {
  type Error = Infallible;
  func try_from(value: U) -> Result<T, Infallible> {
    Result::Ok(value.into())
  }
}

impl<T, U: TryFrom<T>> TryInto<U> for T {
  type Error = U::Error;
  func try_into(self: T) -> Result<U, U::Error> {
    U::try_from(self)
  }
}
```

The first returns the same value unchanged. The second delegates to the
destination type's `From<T>` implementation, so a type implements `From` once
and callers can use either `T::from(value)` or `value.into()`. The third
delegates to `Into` and uses [`Infallible`] as its error type. The fourth
delegates to the destination type's `TryFrom<T>` implementation. Do not
implement `Into` or `TryInto` directly when the corresponding `From` or
`TryFrom` implementation can express the conversion. None of these traits is
in either prelude, so import the trait whose method or bound the code names.

The `TryFrom` blanket applies only under `U: Into<T>`. A manual `TryFrom`
implementation for a type that does not implement `From` is disjoint from it
and both implementations coexist. A manual `TryFrom` for a type that also
implements `From` overlaps the blanket and is rejected by coherence.

## Conversion errors

| Type | Meaning | Human formatting | Developer formatting |
|------|---------|------------------|----------------------|
| `Infallible` | no value exists; the error of an infallible conversion | unreachable | unreachable |
| `TryFromIntError` | integer value outside the destination range | `value out of range for this integer type` | `TryFromIntError` |
| `CharTryFromError` | code point is not a Unicode scalar value | `value is not a Unicode scalar value` | `CharTryFromError` |
| `TryFromFloatError::NotFinite` | NaN or infinity converted to an integer | `cannot convert a non-finite float to an integer` | `TryFromFloatError::NotFinite` |
| `TryFromFloatError::Overflow` | finite float outside the destination range | `float value out of range for this integer type` | `TryFromFloatError::Overflow` |
| `Utf8Error` | bytes at `valid_up_to` are not valid UTF-8 | `invalid UTF-8 at byte N` | `Utf8Error { valid_up_to: N, error_len: Some(M) }` or `... None }` |
| `TryReserveError` | allocation capacity overflow or allocator refusal | `the requested capacity is too large` or `the allocator could not provide memory` | `TryReserveError::CapacityOverflow` or `TryReserveError::AllocationFailed` |
| `FromUtf8Error<A>` | `Vec<u8, A>` is not valid UTF-8 | `invalid UTF-8 at byte N` | `FromUtf8Error { valid_up_to: N, error_len: Some(M) }` or `... None }` |
| `NulError` | interior zero byte at position N | `interior zero byte at position N` | `NulError { position: N }` |
| `CStringError` | interior zero or allocation failure | `interior zero byte at position N` or a `TryReserveError` message | `CStringError::InteriorNul(NulError { position: N })` or `CStringError::Allocation(TryReserveError::...)` |
| `IntoStringError<A>` | `CString<A>` is not valid UTF-8 | `invalid UTF-8 at byte N` | `IntoStringError { valid_up_to: N, error_len: Some(M) }` or `... None }` |
| `FromVecWithNulError<A>` | owned buffer is not NUL-terminated or has an interior zero | `buffer is not NUL-terminated` or `interior zero byte at position N` | `FromVecWithNulError::NotNulTerminated` or `FromVecWithNulError::InteriorNul { position: N }` |
| `FromBytesWithNulError` | byte view is not NUL-terminated or has an interior zero | `buffer is not NUL-terminated` or `interior zero byte at position N` | `FromBytesWithNulError::NotNulTerminated` or `FromBytesWithNulError::InteriorNul(N)` |
| `OsStringError` | invalid platform encoding or allocation failure | `bytes are not valid for the platform OS string encoding` or a `TryReserveError` message | `OsStringError::InvalidEncoding` or `OsStringError::Allocation(TryReserveError::...)` |
| `OsIntoStringError<A>` | `OsString<A>` is not valid UTF-8 | `invalid UTF-8 at byte N` | `OsIntoStringError { valid_up_to: N, error_len: Some(M) }` or `... None }` |

`Infallible` is an empty enum: it has no values, so a function that returns it
cannot return through that type. `TryFromIntError` and `CharTryFromError` have
private state and no public constructor; a caller observes only equality,
cloning, formatting, and the `Error` contract. `TryFromFloatError` is an enum
with `NotFinite` and `Overflow` variants. `Infallible`, `TryFromIntError`,
`CharTryFromError`, and `TryFromFloatError` implement `Copy`, `Clone`,
`PartialEq`, `Eq`, `Format<Human>`, `Format<Developer>`, and
[`Error`](error.md). `Utf8Error` implements `Copy`, both formatting traits, and
[`Error`](error.md). Every hosted conversion error listed above implements
`Format<Human>`, `Format<Developer>`, and [`Error`](error.md); the allocation
errors delegate their message to `TryReserveError`.

## Standard library implementations

| Trait | Type | Conversion |
|-------|------|------------|
| `From<ErrorKind>` | `core::io::Error` | builds the default error for a kind |
| `AsRef<str>` | `String<A>` | shared `str` view of the content |
| `AsRef<[u8]>` | `String<A>` | shared view of the UTF-8 bytes |
| `From<String<A>>` | `Vec<u8, A>` | transfers the byte allocation without copying |
| `TryFrom<*str>` | `String` | copies text; error `TryReserveError` |
| `TryFrom<Vec<u8, A>>` | `String<A>` | validates UTF-8; error `FromUtf8Error<A>` |
| `From<FromUtf8Error<A>>` | `Vec<u8, A>` | recovers the bytes that failed validation |
| `AsRef<[T]>` | `Vec<T, A>` | shared slice view of the initialized elements |
| `AsMut<[T]>` | `Vec<T, A>` | exclusive slice view of the initialized elements |
| `AsRef<T>` | `Box<T, A>` | safe shared view of the boxed value |
| `AsMut<T>` | `Box<T, A>` | safe exclusive view of the boxed value |
| `AsRef<[u8]>` | `CStr` | content bytes without the terminator |
| `AsRef<[u8]>` | `CString<A>` | content bytes without the terminator |
| `From<CString<A>>` | `Vec<u8, A>` | transfers the byte allocation without the terminator |
| `TryFrom<*str>` | `CString` | copies text and appends NUL; error `CStringError` |
| `TryFrom<*[u8]>` | `CString` | copies bytes and appends NUL; error `CStringError` |
| `TryFrom<Vec<u8, A>>` | `CString<A>` | adopts a NUL-terminated buffer; error `FromVecWithNulError<A>` |
| `From<FromVecWithNulError<A>>` | `Vec<u8, A>` | recovers the owned buffer after a failed adoption |
| `TryFrom<CString<A>>` | `String<A>` | validates UTF-8; error `IntoStringError<A>` |
| `From<IntoStringError<A>>` | `CString<A>` | recovers the original C string after failed UTF-8 validation |
| `AsRef<[u8]>` | `OsStr` | native platform bytes |
| `AsRef<[u8]>` | `OsString<A>` | native platform bytes |
| `From<*str>` | `OsStr` | creates a view without copying |
| `From<OsString<A>>` | `Vec<u8, A>` | transfers the native byte allocation |
| `TryFrom<*str>` | `OsString` | copies UTF-8 bytes; error `TryReserveError` |
| `TryFrom<*[u8]>` | `OsString` | validates and copies native bytes; error `OsStringError` |
| `TryFrom<Vec<u8, A>>` | `OsString<A>` | adopts a validated buffer; error `OsStringError` |
| `TryFrom<OsString<A>>` | `String<A>` | validates UTF-8; error `OsIntoStringError<A>` |
| `From<OsIntoStringError<A>>` | `OsString<A>` | recovers the owned string from a failed conversion |
| `AsRef<OsStr>` | `Path` | underlying OS string view |
| `From<OsStr>` | `Path` | wraps the view without copying |
| `From<*str>` | `Path` | creates a path view without copying |
| `From<OsString>` | `PathBuf` | creates an owned path without copying |
| `From<PathBuf>` | `OsString` | returns the owned OS string |
| `TryFrom<*Path>` | `PathBuf` | copies a borrowed path; error `TryReserveError` |
| `TryFrom<*str>` | `PathBuf` | copies UTF-8 text into a path; error `TryReserveError` |
| `TryFrom<PathBuf>` | `String` | validates path bytes as UTF-8; error `OsIntoStringError` |

The fallible `TryFrom` implementations are trait entry points over the existing
inherent constructors and do not replace them: `String::from_str`,
`String::from_utf8`, `CString::new`, `CString::from_vec_with_nul`,
`OsString::from_str`, `OsString::from_bytes`, `PathBuf::from_str`, and
`PathBuf::from_path` remain available for concrete calls, allocator selection,
and constructor documentation. A failed fallible conversion keeps the original
allocation in its error (`FromUtf8Error::into_bytes`, `FromVecWithNulError`'s
recovery `From` impl, `IntoStringError`'s recovery `From` impl,
`OsIntoStringError::into_os_string`), and the recovery `From` implementations
transfer that allocation without copying it.

## Primitive conversions

Every type also has the reflexive `From<T> for T` implementation, so a same-type
conversion is not repeated in the tables below.

### Exact integer widening (`From`)

Integer widening that is exact for every source value is a `From`
implementation. The pointer-width rows apply only under
`@cfg(target.pointer_width == 32)` or `@cfg(target.pointer_width == 64)`.

| Source | Destinations |
|--------|--------------|
| `i8` | `i16`, `i32`, `i64`, `i128`, `isize` |
| `i16` | `i32`, `i64`, `i128`, `isize` |
| `i32` | `i64`, `i128`, `isize` |
| `i64` | `i128`, `isize` (64-bit only) |
| `isize` | `i64`, `i128`, `i32` (32-bit only) |
| `u8` | `u16`, `u32`, `u64`, `u128`, `usize`, `i16`, `i32`, `i64`, `i128`, `isize` |
| `u16` | `u32`, `u64`, `u128`, `usize`, `i32`, `i64`, `i128`, `isize` |
| `u32` | `u64`, `u128`, `usize`, `i64`, `i128`, `isize` (64-bit only) |
| `u64` | `u128`, `i128`, `usize` (64-bit only) |
| `usize` | `u64`, `u128`, `i128`, `i64` (32-bit only), `u32` (32-bit only) |

### Fallible integer conversions (`TryFrom`)

Every ordered pair of distinct primitive integer types that is not an exact
widening in the table above implements `TryFrom<Source> for Destination` with
`TryFromIntError`. This covers every narrowing, every signed-to-unsigned pair
(including same-width pairs), every unsigned-to-signed pair that can exceed the
signed maximum, and every pointer-width pair for which exactness depends on the
target.

```seal
let wide: i64 = i64::from(255u8);
let narrow: Result<u8, TryFromIntError> = u8::try_from(300u16);
assert(wide == 255);
assert(narrow.is_err());
```

### Characters, booleans, and floats

| Source | Destination | Trait | Error |
|--------|-------------|-------|-------|
| `bool` | `u8`, `i32` | `From` | none (`false` is 0, `true` is 1) |
| `char` | `u32` | `From` | none |
| `u8` | `char` | `From` | none (Latin-1 scalar) |
| `char` | `u8`, `u16` | `TryFrom` | `CharTryFromError` (code point above destination maximum) |
| `u32` | `char` | `TryFrom` | `CharTryFromError` (surrogate or above `U+10FFFF`) |
| `f32` | `f64` | `From` | none (preserves infinities, NaN, and signed zero) |
| `f32`, `f64` | every signed and unsigned integer type | `TryFrom` | `TryFromFloatError` |

Float-to-integer conversions truncate toward zero, reject NaN and infinities
with `TryFromFloatError::NotFinite`, and reject out-of-range finite values with
`TryFromFloatError::Overflow`.

## User implementations

State `From` on the destination type. `Into` comes from the blanket
implementation.

```seal
struct Code {
  value: i32,
}

impl From<i32> for Code {
  func from(value: i32) -> Code {
    Code { value: value }
  }
}

func convert<U, T: Into<U>>(value: T) -> U {
  value.into()
}

let code: Code = convert(7);
assert(code.value == 7);
```

For a conversion that can reject input, choose an error type and implement
`TryFrom` on the destination. `TryInto` comes from the blanket implementation.

```seal
struct Even {
  value: i32,
}

struct NotEven {
  value: i32,
}

impl TryFrom<i32> for Even {
  type Error = NotEven;

  func try_from(value: i32) -> Result<Even, NotEven> {
    if value % 2 == 0 {
      Result::Ok(Even { value: value })
    } else {
      Result::Err(NotEven { value: value })
    }
  }
}

func parse<U, T: TryFrom<U>>(value: U) -> Result<T, <T as TryFrom<U>>::Error> {
  T::try_from(value)
}
```

Generic code can also write `T: TryFrom<U, Error = Infallible>` to require an
infallible conversion and receive `Result<T, Infallible>` from the call.

`AsRef` and `AsMut` return a reference tied to the receiver. A view implementation
must point into the receiver's own storage and must not return a dangling or
temporary reference. When the borrowed form also serves as an equivalent lookup
key, implement [`core::borrow::Borrow`](borrow.md) instead of `AsRef`.

## Edge cases

- The reflexive `From<T> for T` and the blanket `Into`, `TryFrom`, and
  `TryInto` are the only conversions every type has. Numeric conversions are
  explicit through the primitive `From` and `TryFrom` implementations; there
  is no implicit coercion between numeric types.
- A `From` implementation supplies `TryFrom` with `Infallible` as the error
  type. A manual `TryFrom` implementation supplies `TryInto` with the same
  error type; it does not need to repeat `try_into`.
- `Infallible` has no values, so a `match` on an `Infallible` value has no arm
  to run. Do not add a catch-all arm for it: that arm is unreachable.
- Converting an owned allocation (`String`, `CString`, `OsString`) into
  `Vec<u8>` transfers the allocation; it does not copy or allocate.
- A failed UTF-8 conversion keeps its bytes recoverable as `Vec<u8>` through
  `From<FromUtf8Error<A>>`.
- A `Path` view borrowed from a string does not extend the string's lifetime.
- `Option` and `Result` keep their own `as_ref` and `as_mut` methods, which
  return an option or result of references rather than a single view.
