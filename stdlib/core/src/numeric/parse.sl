//! Integer parsing in every radix from `2` to `36`.
//!
//! The parser is shared by every integer width. It accepts an optional leading
//! `+`, a leading `-` only for signed destinations, and one or more ASCII digits
//! valid in the requested radix. Whitespace, underscores, trailing bytes, and
//! bytes at or above `0x80` are invalid digits. A failure carries the same
//! `ParseError` kind and byte index as the decimal `FromStr` parsers.

module numeric;

use from_str::ParseError;
use from_str::ParseErrorKind;
use option::Option;
use result::Result;

/// Rejects a radix outside the supported range at the call site.
internal const func validate_radix(radix: u32) {
  if radix < 2u32 || radix > 36u32 {
    panic("radix must be in 2..=36");
  }
}

/// Returns the numeric value of one ASCII digit, or `Option::None`.
internal const func digit_value(byte: u8) -> Option<u32> {
  if byte >= 48u8 && byte <= 57u8 {
    return Option::Some((byte - 48u8) as u32);
  }
  if byte >= 65u8 && byte <= 90u8 {
    return Option::Some((byte - 65u8 + 10u8) as u32);
  }
  if byte >= 97u8 && byte <= 122u8 {
    return Option::Some((byte - 97u8 + 10u8) as u32);
  }
  Option::None
}

/// Parses a signed or unsigned integer magnitude in `radix`.
///
/// `positive_max` is the largest positive magnitude; `negative_max` is zero
/// for unsigned destinations, so a leading `-` is rejected at byte zero, and is
/// `positive_max + 1` for signed destinations.
internal const func parse_bytes_radix(
  bytes: *[u8],
  radix: u32,
  positive_max: u128,
  negative_max: u128,
) -> Result<(u128, bool), ParseError> {
  let length = bytes.len();
  if length == 0 {
    return Result::Err(ParseError::new(ParseErrorKind::Empty, 0));
  }
  let first = bytes[0];
  let mut index: usize = 0;
  let mut negative = false;
  if first == 45u8 {
    if negative_max == 0u128 {
      return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, 0));
    }
    negative = true;
    index = 1;
  } else if first == 43u8 {
    index = 1;
  }
  let start = index;
  let maximum = if negative { negative_max } else { positive_max };
  let radix_u128 = radix as u128;
  let mut value: u128 = 0u128;
  while index < length {
    let byte = bytes[index];
    let digit = match digit_value(byte) {
      Option::Some(value) => value,
      Option::None => {
        return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
      }
    };
    if digit >= radix {
      return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
    }
    let digit_u128 = digit as u128;
    if digit_u128 > maximum || value > (maximum - digit_u128) / radix_u128 {
      return Result::Err(ParseError::new(ParseErrorKind::Overflow, index));
    }
    value = value * radix_u128 + digit_u128;
    index += 1;
  }
  if index == start {
    return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
  }
  Result::Ok((value, negative))
}

/// Generates the radix parsing methods for one signed integer type.
macro signed_parse -> item {
  ($ty:ty) => {
    impl $ty {
      /// Parses `src` in `radix`, or returns the reason and byte index.
      ///
      /// # Panics
      ///
      /// Panics when `radix` is outside `2..=36`.
      public const func from_str_radix(src: *str, radix: u32) -> Result<$ty, ParseError> {
        validate_radix(radix);
        let positive_max = Self::MAX as u128;
        let negative_max = positive_max + 1u128;
        match parse_bytes_radix(src.as_bytes(), radix, positive_max, negative_max) {
          Result::Ok(pair) => {
            if !pair.1 {
              return Result::Ok(pair.0 as $ty);
            }
            if pair.0 == negative_max {
              return Result::Ok(Self::MIN);
            }
            Result::Ok(-(pair.0 as $ty))
          }
          Result::Err(error) => Result::Err(error),
        }
      }

      /// Parses a decimal byte slice, or returns the reason and byte index.
      public const func from_ascii(src: *[u8]) -> Result<$ty, ParseError> {
        Self::from_ascii_radix(src, 10u32)
      }

      /// Parses a byte slice in `radix`, or returns the reason and byte index.
      ///
      /// # Panics
      ///
      /// Panics when `radix` is outside `2..=36`.
      public const func from_ascii_radix(src: *[u8], radix: u32) -> Result<$ty, ParseError> {
        validate_radix(radix);
        let positive_max = Self::MAX as u128;
        let negative_max = positive_max + 1u128;
        match parse_bytes_radix(src, radix, positive_max, negative_max) {
          Result::Ok(pair) => {
            if !pair.1 {
              return Result::Ok(pair.0 as $ty);
            }
            if pair.0 == negative_max {
              return Result::Ok(Self::MIN);
            }
            Result::Ok(-(pair.0 as $ty))
          }
          Result::Err(error) => Result::Err(error),
        }
      }
    }
  };
}

/// Generates the radix parsing methods for one unsigned integer type.
macro unsigned_parse -> item {
  ($ty:ty) => {
    impl $ty {
      /// Parses `src` in `radix`, or returns the reason and byte index.
      ///
      /// # Panics
      ///
      /// Panics when `radix` is outside `2..=36`.
      public const func from_str_radix(src: *str, radix: u32) -> Result<$ty, ParseError> {
        validate_radix(radix);
        match parse_bytes_radix(src.as_bytes(), radix, Self::MAX as u128, 0u128) {
          Result::Ok(pair) => Result::Ok(pair.0 as $ty),
          Result::Err(error) => Result::Err(error),
        }
      }

      /// Parses a decimal byte slice, or returns the reason and byte index.
      public const func from_ascii(src: *[u8]) -> Result<$ty, ParseError> {
        Self::from_ascii_radix(src, 10u32)
      }

      /// Parses a byte slice in `radix`, or returns the reason and byte index.
      ///
      /// # Panics
      ///
      /// Panics when `radix` is outside `2..=36`.
      public const func from_ascii_radix(src: *[u8], radix: u32) -> Result<$ty, ParseError> {
        validate_radix(radix);
        match parse_bytes_radix(src, radix, Self::MAX as u128, 0u128) {
          Result::Ok(pair) => Result::Ok(pair.0 as $ty),
          Result::Err(error) => Result::Err(error),
        }
      }
    }
  };
}

signed_parse!(i8);
signed_parse!(i16);
signed_parse!(i32);
signed_parse!(i64);
signed_parse!(i128);
signed_parse!(isize);

unsigned_parse!(u8);
unsigned_parse!(u16);
unsigned_parse!(u32);
unsigned_parse!(u64);
unsigned_parse!(u128);
unsigned_parse!(usize);
