# `core::error`

Reportable errors and error chains.

```seal
use core::error::Error;

fn source_name<'a, E: Error<'a>>(error: *'a E) -> Option<*'a dyn Error<'a>> {
  error.source()
}
```

`Error` belongs to `core`: it needs only formatting and `Option`, so a package
without an allocator or operating system can describe failures and walk their
causes. `std::error` is an alias of `core::error`, so both paths name the same
trait. It is not in either prelude; import `core::error::Error` or
`std::error::Error` where the bound or method is used.

## Trait

```seal
public trait Error<'a>: Format<Developer> + Format<Human> {
  func source(self: *'a Self) -> Option<*'a dyn Error<'a>> {
    Option::None
  }
}
```

An implementation must be printable for people (`Format<Human>`) and for
diagnostics (`Format<Developer>`). The `source` method has a default returning
`Option::None`; an error that wraps another error overrides it to return the
underlying cause. The returned trait object borrows for the same lifetime `'a`
as the error, so walking a chain cannot outlive the value that owns it.

## Standard library implementations

| Type | Module | Notes |
|------|--------|-------|
| `ParseError` | `core::from_str` | has a developer presentation with kind and byte index |
| `TryFromIntError` | `core::convert` | integer conversion outside the destination range |
| `CharTryFromError` | `core::convert` | code point that is not a Unicode scalar value |
| `TryFromFloatError` | `core::convert` | non-finite or out-of-range float conversion |
| `Infallible` | `core::convert` | empty enum used by infallible conversions |
| `Utf8Error` | `core::str` | invalid UTF-8 position and invalid sequence length |
| `io::Error` | `core::io` | has no nested source by default |
| `ClockError` | `std::time` | has no nested source by default |

`core::io::Error` also implements `From<ErrorKind>`, so
`io::Error::from(kind)` and `kind.into()` build the default error for a kind.

## User implementations

Implement both formatting traits on the error type, then add the empty `Error`
implementation when the error has no nested cause:

```seal
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;

struct OpenError {
  code: i32,
}

impl Format<Human> for OpenError {
  func fmt(self: *OpenError, f: *mut Formatter) -> Result<(), FmtError> {
    f.integer((*self).code as i128, 10)
  }
}

impl Format<Developer> for OpenError {
  func fmt(self: *OpenError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("OpenError(")?;
    f.integer((*self).code as i128, 10)?;
    f.text(")")
  }
}

impl<'a> Error<'a> for OpenError {}
```

An error that wraps another error overrides `source`:

```seal
struct Wrapped<'a> {
  cause: *'a dyn Error<'a>,
}

impl<'a> Error<'a> for Wrapped<'a> {
  func source(self: *'a Self) -> Option<*'a dyn Error<'a>> {
    Option::Some((*self).cause)
  }
}
```

## Edge cases

- `source` returns a trait object, so the caller can format or walk the cause
  without knowing its concrete type.
- The default `source` returns `Option::None`; an implementation with a cause
  must override it, or the chain stops early.
- The source lifetime is the error's borrow lifetime. Store an owned cause or
  borrow it for at least as long as the wrapper; do not return a reference to a
  temporary.
- `Error` does not require `Display`-style allocation: formatting goes through
  `Formatter`, so `core` needs no heap.
