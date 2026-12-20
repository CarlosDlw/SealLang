# `core::convert`

Value, reference, and view conversions.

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

The module defines two pairs of contracts. [`From`] and [`Into`] transfer or
build a value of another type. [`AsRef`] and [`AsMut`] lend a shared or
exclusive view of a value without taking ownership.

## Traits

```seal
public trait From<T> {
  func from(value: T) -> Self;
}

public trait Into<T> {
  func into(self: Self) -> T;
}

public trait AsRef<T: ?Sized> {
  func as_ref(self: *Self) -> *T;
}

public trait AsMut<T: ?Sized> {
  func as_mut(self: *mut Self) -> *mut T;
}
```

`From` and `Into` must be infallible and preserve the meaning of the input. A
conversion that can reject a value returns a `Result` instead. `AsRef` and
`AsMut` are cheap view conversions: they borrow the owner, do not allocate, and
must keep the owner's invariants valid while the view is used.

`T` is `?Sized` for `AsRef` and `AsMut`, so an owned container can lend an
unsized view such as `str`, `[T]`, or `OsStr`. The same relaxed parameter rule
applies to any user trait whose parameter is declared `?Sized`; a trait parameter
without `?Sized` still rejects an unsized argument.

## Blanket implementations

The module provides two implementations over every matching type:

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
```

The first returns the same value unchanged. The second delegates to the
destination type's `From<T>` implementation, so a type implements `From` once
and callers can use either `T::from(value)` or `value.into()`. Do not implement
`Into` directly when `From` can express the conversion. Both traits are in
neither prelude, so import the trait whose method or bound the code names.

## Standard library implementations

| Trait | Type | Conversion |
|-------|------|------------|
| `From<ErrorKind>` | `core::io::Error` | builds the default error for a kind |
| `AsRef<str>` | `String<A>` | shared `str` view of the content |
| `AsRef<[u8]>` | `String<A>` | shared view of the UTF-8 bytes |
| `From<String<A>>` | `Vec<u8, A>` | transfers the byte allocation without copying |
| `From<FromUtf8Error<A>>` | `Vec<u8, A>` | recovers the bytes that failed validation |
| `AsRef<[T]>` | `Vec<T, A>` | shared slice view of the initialized elements |
| `AsMut<[T]>` | `Vec<T, A>` | exclusive slice view of the initialized elements |
| `AsRef<T>` | `Box<T, A>` | safe shared view of the boxed value |
| `AsMut<T>` | `Box<T, A>` | safe exclusive view of the boxed value |
| `AsRef<[u8]>` | `CStr` | content bytes without the terminator |
| `AsRef<[u8]>` | `CString<A>` | content bytes without the terminator |
| `From<CString<A>>` | `Vec<u8, A>` | transfers the byte allocation without the terminator |
| `AsRef<[u8]>` | `OsStr` | native platform bytes |
| `AsRef<[u8]>` | `OsString<A>` | native platform bytes |
| `From<*str>` | `OsStr` | creates a view without copying |
| `From<OsString<A>>` | `Vec<u8, A>` | transfers the native byte allocation |
| `From<OsIntoStringError<A>>` | `OsString<A>` | recovers the owned string from a failed conversion |
| `AsRef<OsStr>` | `Path` | underlying OS string view |
| `From<OsStr>` | `Path` | wraps the view without copying |
| `From<*str>` | `Path` | creates a path view without copying |
| `From<OsString>` | `PathBuf` | creates an owned path without copying |
| `From<PathBuf>` | `OsString` | returns the owned OS string |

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

`AsRef` and `AsMut` return a reference tied to the receiver. A view implementation
must point into the receiver's own storage and must not return a dangling or
temporary reference. When the borrowed form also serves as an equivalent lookup
key, implement [`core::borrow::Borrow`](borrow.md) instead of `AsRef`.

## Edge cases

- The reflexive `From<T> for T` and the blanket `Into` are the only conversions
  every type has. No numeric widening is implicit through these traits.
- Converting an owned allocation (`String`, `CString`, `OsString`) into
  `Vec<u8>` transfers the allocation; it does not copy or allocate.
- A failed UTF-8 conversion keeps its bytes recoverable as `Vec<u8>` through
  `From<FromUtf8Error<A>>`.
- A `Path` view borrowed from a string does not extend the string's lifetime.
- `Option` and `Result` keep their own `as_ref` and `as_mut` methods, which
  return an option or result of references rather than a single view.
