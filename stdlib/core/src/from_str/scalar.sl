//! `FromStr` for the scalar types that are not numbers.

module from_str;

use result::Result;

impl FromStr for bool {
  func from_str(text: *str) -> Result<bool, ParseError> {
    if text.len() == 0 {
      return Result::Err(ParseError::new(ParseErrorKind::Empty, 0));
    }
    if text == "true" {
      return Result::Ok(true);
    }
    if text == "false" {
      return Result::Ok(false);
    }
    Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, 0))
  }
}

impl FromStr for char {
  func from_str(text: *str) -> Result<char, ParseError> {
    let mut chars = text.chars();
    if !chars.has_next() {
      return Result::Err(ParseError::new(ParseErrorKind::Empty, 0));
    }
    let value = chars.next();
    if chars.has_next() {
      return Result::Err(ParseError::new(ParseErrorKind::InvalidDigit, value.len_utf8()));
    }
    Result::Ok(value)
  }
}
