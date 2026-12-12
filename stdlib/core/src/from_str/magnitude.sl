//! The digit reader shared by the numeric implementations of `FromStr`.
//!
//! One reader serves every integer: it validates the sign, accumulates the
//! digits, and stops before the accumulated value could pass the caller's limit.
//! The limit is the magnitude the destination type can hold, so an overflowing
//! input is reported at the digit that overflowed instead of wrapping.

module from_str;

use result::Result;

/// Returns whether `byte` is an ASCII decimal digit.
internal func is_digit(byte: u8) -> bool {
  byte >= 48u8 && byte <= 57u8
}

/// Reads the digits of `text` from `start`, never passing `max`.
///
/// Returns the accumulated value and the offset just past the last digit. The
/// reader stops at the first non-digit; the caller decides whether that byte is
/// allowed.
///
/// The check `value > (max - digit) / 10` is exact and cannot overflow: when it
/// holds, `value * 10 + digit` is at most `max`.
internal func read_digits(
  text: *str,
  start: usize,
  max: u128,
) -> Result<(u128, usize), ParseError> {
  let bytes = text.as_bytes();
  let len = bytes.len();
  let mut index = start;
  let mut value: u128 = 0u128;
  while index < len {
    let byte = bytes[index];
    if !is_digit(byte) {
      break;
    }
    let digit = (byte - 48u8) as u128;
    if digit > max || value > (max - digit) / 10u128 {
      return Result::Err(ParseError::new(ParseErrorKind::Overflow, index));
    }
    value = value * 10u128 + digit;
    index += 1;
  }
  if index == start {
    return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, start));
  }
  Result::Ok((value, index))
}

/// Reads one optional sign and the digits after it.
///
/// Returns the magnitude, whether the sign was negative, and the offset just
/// past the last digit. A negative sign is accepted only when `negative_max` is
/// not zero, which is how an unsigned type rejects one.
internal func read_magnitude(
  text: *str,
  positive_max: u128,
  negative_max: u128,
) -> Result<(u128, bool, usize), ParseError> {
  let bytes = text.as_bytes();
  let len = bytes.len();
  if len == 0 {
    return Result::Err(ParseError::new(ParseErrorKind::Empty, 0));
  }
  let first = bytes[0];
  if first == 45u8 {
    if negative_max == 0u128 {
      return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, 0));
    }
    return match read_digits(text, 1, negative_max) {
      Result::Ok(pair) => Result::Ok((pair.0, true, pair.1)),
      Result::Err(error) => Result::Err(error),
    };
  }
  if first == 43u8 {
    return match read_digits(text, 1, positive_max) {
      Result::Ok(pair) => Result::Ok((pair.0, false, pair.1)),
      Result::Err(error) => Result::Err(error),
    };
  }
  match read_digits(text, 0, positive_max) {
    Result::Ok(pair) => Result::Ok((pair.0, false, pair.1)),
    Result::Err(error) => Result::Err(error),
  }
}

/// Reads a whole integer text, rejecting trailing characters.
///
/// This is the reader every integer implementation uses: the sign, the digits,
/// and the end of the text, with no byte left over.
internal func whole_magnitude(
  text: *str,
  positive_max: u128,
  negative_max: u128,
) -> Result<(u128, bool), ParseError> {
  let len = text.len();
  return match read_magnitude(text, positive_max, negative_max) {
    Result::Ok(pair) => {
      if pair.2 != len {
        Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, pair.2))
      } else {
        Result::Ok((pair.0, pair.1))
      }
    }
    Result::Err(error) => Result::Err(error),
  };
}
