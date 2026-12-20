# `core::from_str`: text to value

`core::from_str` is the contract a type implements to be built from decimal
text, and the home of the error a rejected parse returns. The call site is
`str::parse`, which asks the chosen type for its own answer.

```seal
let count = "42".parse::<i32>()?;
let ratio = "0.5".parse::<f64>()?;
let enabled = "true".parse::<bool>()?;
```

## The trait

```seal
public trait FromStr {
  func from_str(text: *str) -> Result<Self, ParseError>;
}
```

The turbofish decides the type, and that type's implementation owns the grammar
it accepts. Nothing in the compiler knows about `parse`: it is an ordinary
generic function with a bound.

```seal
// core/src/str/parse.sl
impl str {
  public func parse<T: FromStr>(self: *str) -> Result<T, ParseError> {
    T::from_str(self)
  }
}
```

A user type opts in by implementing the trait:

```seal
struct Port {
  number: u16,
}

impl FromStr for Port {
  func from_str(text: *str) -> Result<Port, ParseError> {
    match text.parse::<u16>() {
      Result::Ok(number) => Result::Ok(Port { number: number }),
      Result::Err(error) => Result::Err(error),
    }
  }
}

let port = "8080".parse::<Port>()?;
```

The trait is public, so a generic function can require it:

```seal
func read<T: FromStr>(text: *str) -> Result<T, ParseError> {
  text.parse::<T>()
}
```

## What each type accepts

| Type | Accepted text |
|------|----------------|
| `i8`, `i16`, `i32`, `i64`, `i128`, `isize` | an optional `+` or `-`, then digits, inside the type's range |
| `u8`, `u16`, `u32`, `u64`, `u128`, `usize` | an optional `+`, then digits, inside the type's range |
| `f32`, `f64` | `[+-] digits [. digits] [e [+-] digits]`, with at least one digit before or after the point, plus `inf`, `infinity`, and `nan` in any case, each with an optional sign |
| `bool` | exactly `true` or `false` |
| `char` | exactly one Unicode scalar value |

`usize` and `isize` follow the 64-bit target this library is built for. An
integer parse never wraps: a value outside the range is `ParseErrorKind::
Overflow`. The text is not trimmed and no separator is accepted, so `" 42"`,
`"1_000"`, and `"42 "` are errors. Write `text.trim().parse::<T>()` to accept
surrounding whitespace.

## Radix and byte-slice parsing

Every integer type also exposes three associated `const func` parsers from
`core::numeric`. They return the same `Result<_, ParseError>` and are available
at run time and in constant expressions; `str::parse` stays the decimal trait
call and is not `const`.

| Function | Input | Behavior |
|----------|-------|----------|
| `Type::from_str_radix(src: *str, radix: u32)` | text | Parses an optional `+`, a leading `-` only for signed types, and one or more digits in `radix` |
| `Type::from_ascii(src: *[u8])` | bytes | Decimal byte-slice form, equivalent to `from_ascii_radix(src, 10)` |
| `Type::from_ascii_radix(src: *[u8], radix: u32)` | bytes | Parses the byte slice in `radix` |

```seal
let hex = u8::from_str_radix("ff", 16)?;
let negative = i16::from_str_radix("-32768", 10)?;
let from_bytes = u32::from_ascii(&[52u8, 50u8, 53u8][..])?;
const CONST_HEX: u8 = match u8::from_str_radix("2a", 16) {
  Result::Ok(value) => value,
  Result::Err(_) => 0u8,
};
```

Digits use `0-9`, `a-z`, and `A-Z` up to the requested radix, so radix `2`
accepts `0` and `1` and radix `36` accepts `0-9`, `a-z`, and `A-Z` with either
case. Whitespace, underscores, trailing bytes, a `-` for unsigned types, and
bytes at or above `0x80` are invalid. A radix outside `2..=36` is a programmer
error: the call panics with `radix must be in 2..=36` at run time, and a
constant call reports `E4027`. Empty input is `Empty` at index `0`; the first
invalid byte is `InvalidDigit` at its byte index, and the first digit that would
pass the type range is `Overflow` at that digit's byte index.

## The error

```seal
public enum ParseErrorKind {
  Empty,
  InvalidDigit,
  Overflow,
}

public struct ParseError { /* kind and byte index */ }
```

| Kind | Meaning |
|------|---------|
| `Empty` | the text holds no character to read |
| `InvalidDigit` | a character the type cannot accept, a sign with no digits, or text past the value |
| `Overflow` | the digits name a value outside the type's range |

`index()` is a byte offset into the text: the offending character, or the text
length when the value ran past the last digit. `kind()` returns the reason. The
error implements `Format<Human>`, so a format argument renders it as
`invalid character at byte 2`.

The error is a value, never a panic: every implementation returns it, and the
caller chooses between `?`, `unwrap`, and a `match`.

## Accuracy of the float parser

The significant digits accumulate into a wide integer, and the value is that
integer converted to the destination type and scaled by one power of ten. One
scaling step keeps the rounding at a single point instead of one per digit.
Digits past the nineteenth move into the exponent, which cannot change a binary
float result. An exponent the destination cannot express becomes infinity or
zero, which is the value the decimal form names.
