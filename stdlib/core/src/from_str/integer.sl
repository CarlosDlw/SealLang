//! `FromStr` for every integer type.
//!
//! Each implementation states its own range, so the reader can stop at the digit
//! that overflows and a value that does not fit is an error instead of a wrapped
//! one. `usize` and `isize` follow the 64-bit target this library is built for.

module from_str;

use result::Result;

impl FromStr for u8 {
  func from_str(text: *str) -> Result<u8, ParseError> {
    match whole_magnitude(text, 255u128, 0u128) {
      Result::Ok(pair) => Result::Ok(pair.0 as u8),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for u16 {
  func from_str(text: *str) -> Result<u16, ParseError> {
    match whole_magnitude(text, 65_535u128, 0u128) {
      Result::Ok(pair) => Result::Ok(pair.0 as u16),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for u32 {
  func from_str(text: *str) -> Result<u32, ParseError> {
    match whole_magnitude(text, 4_294_967_295u128, 0u128) {
      Result::Ok(pair) => Result::Ok(pair.0 as u32),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for u64 {
  func from_str(text: *str) -> Result<u64, ParseError> {
    match whole_magnitude(text, 18_446_744_073_709_551_615u128, 0u128) {
      Result::Ok(pair) => Result::Ok(pair.0 as u64),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for u128 {
  func from_str(text: *str) -> Result<u128, ParseError> {
    match whole_magnitude(
      text,
      340_282_366_920_938_463_463_374_607_431_768_211_455u128,
      0u128,
    ) {
      Result::Ok(pair) => Result::Ok(pair.0),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for usize {
  func from_str(text: *str) -> Result<usize, ParseError> {
    match whole_magnitude(text, 18_446_744_073_709_551_615u128, 0u128) {
      Result::Ok(pair) => Result::Ok(pair.0 as usize),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for i8 {
  func from_str(text: *str) -> Result<i8, ParseError> {
    match whole_magnitude(text, 127u128, 128u128) {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as i8);
        }
        // `-MAX - 1` is `MIN` and never overflows.
        if magnitude == 128u128 {
          return Result::Ok(-(127i8) - 1i8);
        }
        Result::Ok(-(magnitude as i8))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for i16 {
  func from_str(text: *str) -> Result<i16, ParseError> {
    match whole_magnitude(text, 32_767u128, 32_768u128) {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as i16);
        }
        if magnitude == 32_768u128 {
          return Result::Ok(-(32_767i16) - 1i16);
        }
        Result::Ok(-(magnitude as i16))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for i32 {
  func from_str(text: *str) -> Result<i32, ParseError> {
    match whole_magnitude(text, 2_147_483_647u128, 2_147_483_648u128) {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as i32);
        }
        if magnitude == 2_147_483_648u128 {
          return Result::Ok(-(2_147_483_647i32) - 1i32);
        }
        Result::Ok(-(magnitude as i32))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for i64 {
  func from_str(text: *str) -> Result<i64, ParseError> {
    match whole_magnitude(text, 9_223_372_036_854_775_807u128, 9_223_372_036_854_775_808u128)
    {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as i64);
        }
        if magnitude == 9_223_372_036_854_775_808u128 {
          return Result::Ok(-(9_223_372_036_854_775_807i64) - 1i64);
        }
        Result::Ok(-(magnitude as i64))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for i128 {
  func from_str(text: *str) -> Result<i128, ParseError> {
    match whole_magnitude(
      text,
      170_141_183_460_469_231_731_687_303_715_884_105_727u128,
      170_141_183_460_469_231_731_687_303_715_884_105_728u128,
    ) {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as i128);
        }
        if magnitude == 170_141_183_460_469_231_731_687_303_715_884_105_728u128 {
          return Result::Ok(
            -(170_141_183_460_469_231_731_687_303_715_884_105_727i128) - 1i128,
          );
        }
        Result::Ok(-(magnitude as i128))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl FromStr for isize {
  func from_str(text: *str) -> Result<isize, ParseError> {
    let maximum = isize::MAX as u128;
    let minimum_magnitude = maximum + 1u128;
    match whole_magnitude(text, maximum, minimum_magnitude) {
      Result::Ok(pair) => {
        let magnitude = pair.0;
        if !pair.1 {
          return Result::Ok(magnitude as isize);
        }
        if magnitude == minimum_magnitude {
          return Result::Ok(isize::MIN);
        }
        Result::Ok(-(magnitude as isize))
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}
