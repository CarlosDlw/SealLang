//! `FromStr` for the binary floating-point types.
//!
//! The parser reads the decimal form once and scales it once: the significant
//! digits accumulate into a wide integer, and the value is that integer
//! converted to the destination type and multiplied or divided by a single power
//! of ten. Scaling once keeps the rounding at one point instead of one per digit,
//! which is the accuracy a hand-written decimal reader can promise.
//!
//! The accepted grammar is `[+-] digits [. digits] [e [+-] digits]`, with at
//! least one digit before or after the point, plus the words `inf`, `infinity`,
//! and `nan` in any case. Text with any other byte, a sign with no digits, or a
//! missing exponent digit is an error at that byte.

module from_str;

use result::Result;

/// The number of significant digits kept before the rest moves into the
/// exponent. A decimal with more digits than this loses only the digits past a
/// `u128`, which cannot change the result of a binary float conversion.
const MAX_SIGNIFICANT: usize = 19;

/// The largest exponent the reader accepts. Past it the value is already
/// infinity or zero in either float type.
const MAX_EXPONENT: i32 = 10_000;

/// Returns positive infinity.
///
/// Multiplying one by ten passes the largest finite value after 309 steps and
/// then stays at infinity, so this builds the value without a literal the
/// grammar may not accept.
internal func infinite() -> f64 {
  let mut value: f64 = 1.0;
  let mut step = 0;
  while step < 400 {
    value = value * 10.0;
    step += 1;
  }
  value
}

/// Returns not-a-number.
internal func not_a_number() -> f64 {
  let value = infinite();
  value - value
}

/// Returns whether `text` equals `word`, ignoring ASCII case.
internal func word_is(text: *str, word: *str) -> bool {
  text.eq_ignore_ascii_case(word)
}

/// Returns `10^exponent`.
///
/// Each step is one correctly rounded multiply or divide, and the loop stops
/// once the value is already infinite or zero, so a large exponent costs no more
/// than the range of the destination type.
internal func power_of_ten(exponent: i32) -> f64 {
  let mut value: f64 = 1.0;
  let mut step: i32 = 0;
  if exponent > 0 {
    while step < exponent && value < infinite() {
      value = value * 10.0;
      step += 1;
    }
  } else {
    while step > exponent && value > 0.0 {
      value = value / 10.0;
      step -= 1;
    }
  }
  value
}

/// Parses one decimal floating-point value as `f64`.
internal func parse_decimal(text: *str) -> Result<f64, ParseError> {
  let len = text.len();
  if len == 0 {
    return Result::Err(ParseError::new(ParseErrorKind::Empty, 0));
  }
  if word_is(text, "inf") || word_is(text, "infinity") || word_is(text, "+inf")
    || word_is(text, "+infinity")
  {
    return Result::Ok(infinite());
  }
  if word_is(text, "-inf") || word_is(text, "-infinity") {
    return Result::Ok(-infinite());
  }
  if word_is(text, "nan") || word_is(text, "+nan") || word_is(text, "-nan")
    || word_is(text, "+NaN")
  {
    return Result::Ok(not_a_number());
  }

  let bytes = text.as_bytes();
  let mut index = 0usize;
  let mut negative = false;
  if bytes[0] == 45u8 || bytes[0] == 43u8 {
    negative = bytes[0] == 45u8;
    index = 1;
  }
  if index == len {
    return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
  }

  let mut mantissa: u128 = 0u128;
  let mut significant = 0usize;
  let mut scale = 0i32;
  let mut digits = 0usize;
  while index < len && is_digit(bytes[index]) {
    let digit = (bytes[index] - 48u8) as u128;
    digits += 1;
    if significant < MAX_SIGNIFICANT {
      mantissa = mantissa * 10u128 + digit;
      significant += 1;
    } else {
      scale += 1;
    }
    index += 1;
  }
  if index < len && bytes[index] == 46u8 {
    index += 1;
    while index < len && is_digit(bytes[index]) {
      let digit = (bytes[index] - 48u8) as u128;
      digits += 1;
      if significant < MAX_SIGNIFICANT {
        mantissa = mantissa * 10u128 + digit;
        significant += 1;
        scale += 1;
      }
      index += 1;
    }
  }
  if digits == 0 {
    return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
  }

  let mut exponent = 0i32;
  if index < len && (bytes[index] == 101u8 || bytes[index] == 69u8) {
    index += 1;
    let mut exponent_negative = false;
    if index < len && (bytes[index] == 45u8 || bytes[index] == 43u8) {
      exponent_negative = bytes[index] == 45u8;
      index += 1;
    }
    let start = index;
    while index < len && is_digit(bytes[index]) {
      let digit = (bytes[index] - 48u8) as i32;
      if exponent < MAX_EXPONENT {
        exponent = exponent * 10 + digit;
      }
      index += 1;
    }
    if index == start {
      return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
    }
    if exponent_negative {
      exponent = -exponent;
    }
  }
  if index != len {
    return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, index));
  }

  let mut value = (mantissa as f64) * power_of_ten(exponent - scale);
  if negative {
    value = -value;
  }
  Result::Ok(value)
}

impl FromStr for f64 {
  func from_str(text: *str) -> Result<f64, ParseError> {
    parse_decimal(text)
  }
}

impl FromStr for f32 {
  func from_str(text: *str) -> Result<f32, ParseError> {
    match parse_decimal(text) {
      Result::Ok(value) => Result::Ok(value as f32),
      Result::Err(error) => Result::Err(error),
    }
  }
}
