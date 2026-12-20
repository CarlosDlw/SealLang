//! Primitive integer, character, boolean, and floating-point conversions.
//!
//! Widening conversions that preserve every value use `From`; every other
//! ordered pair uses `TryFrom` with an exact range check. Pointer-sized pairs
//! are selected by the target pointer width.

module convert;

use option::Option;
use result::Result;

/// Implements an infallible widening conversion between primitive integers.
macro integer_from -> item {
  ($source:ty, $target:ty) => {
    impl From<$source> for $target {
      /// Widens `value` without losing information.
      func from(value: $source) -> $target {
        value as $target
      }
    }
  };
}

/// Implements a fallible conversion between two signed primitive integers.
macro integer_try_from_signed_to_signed -> item {
  ($source:ty, $target:ty) => {
    impl TryFrom<$source> for $target {
      type Error = TryFromIntError;

      /// Converts `value` when it lies inside the destination range.
      func try_from(value: $source) -> Result<$target, TryFromIntError> {
        if value < Self::MIN as $source || value > Self::MAX as $source {
          return Result::Err(TryFromIntError::new());
        }
        Result::Ok(value as $target)
      }
    }
  };
}

/// Implements a fallible conversion from a signed to an unsigned integer.
macro integer_try_from_signed_to_unsigned -> item {
  ($source:ty, $target:ty) => {
    impl TryFrom<$source> for $target {
      type Error = TryFromIntError;

      /// Converts `value` when it is non-negative and inside the destination
      /// range.
      func try_from(value: $source) -> Result<$target, TryFromIntError> {
        if value < 0 || value as u128 > Self::MAX as u128 {
          return Result::Err(TryFromIntError::new());
        }
        Result::Ok(value as $target)
      }
    }
  };
}

/// Implements a fallible conversion from an unsigned primitive integer.
macro integer_try_from_unsigned -> item {
  ($source:ty, $target:ty) => {
    impl TryFrom<$source> for $target {
      type Error = TryFromIntError;

      /// Converts `value` when it lies inside the destination range.
      func try_from(value: $source) -> Result<$target, TryFromIntError> {
        if value as u128 > Self::MAX as u128 {
          return Result::Err(TryFromIntError::new());
        }
        Result::Ok(value as $target)
      }
    }
  };
}

/// Implements a checked conversion from a float to a signed integer.
macro float_to_signed -> item {
  ($float:ty, $int:ty) => {
    impl TryFrom<$float> for $int {
      type Error = TryFromFloatError;

      /// Truncates a finite value in range toward zero; rejects non-finite and
      /// out-of-range values.
      func try_from(value: $float) -> Result<$int, TryFromFloatError> {
        if !value.is_finite() {
          return Result::Err(TryFromFloatError::NotFinite);
        }
        let one = 1.0 as $float;
        let minimum = Self::MIN as $float;
        let upper = (Self::MAX as $float) + one;
        if !(value >= minimum || value > minimum - one) || !(value < upper) {
          return Result::Err(TryFromFloatError::Overflow);
        }
        Result::Ok(value as $int)
      }
    }
  };
}

/// Implements a checked conversion from a float to an unsigned integer.
macro float_to_unsigned -> item {
  ($float:ty, $int:ty) => {
    impl TryFrom<$float> for $int {
      type Error = TryFromFloatError;

      /// Truncates a finite non-negative value in range toward zero; rejects
      /// non-finite, negative, and out-of-range values.
      func try_from(value: $float) -> Result<$int, TryFromFloatError> {
        if !value.is_finite() {
          return Result::Err(TryFromFloatError::NotFinite);
        }
        let one = 1.0 as $float;
        if value < 0.0 as $float {
          return Result::Err(TryFromFloatError::Overflow);
        }
        let upper = (Self::MAX as $float) + one;
        if !(value < upper) {
          return Result::Err(TryFromFloatError::Overflow);
        }
        Result::Ok(value as $int)
      }
    }
  };
}

integer_from!(i16, i128);
integer_from!(i16, i32);
integer_from!(i16, i64);
integer_from!(i16, isize);
integer_from!(i32, i128);
integer_from!(i32, i64);
integer_from!(i32, isize);
integer_from!(i64, i128);
integer_from!(i8, i128);
integer_from!(i8, i16);
integer_from!(i8, i32);
integer_from!(i8, i64);
integer_from!(i8, isize);
integer_from!(isize, i128);
integer_from!(isize, i64);
integer_from!(u16, i128);
integer_from!(u16, i32);
integer_from!(u16, i64);
integer_from!(u16, isize);
integer_from!(u16, u128);
integer_from!(u16, u32);
integer_from!(u16, u64);
integer_from!(u16, usize);
integer_from!(u32, i128);
integer_from!(u32, i64);
integer_from!(u32, u128);
integer_from!(u32, u64);
integer_from!(u32, usize);
integer_from!(u64, i128);
integer_from!(u64, u128);
integer_from!(u8, i128);
integer_from!(u8, i16);
integer_from!(u8, i32);
integer_from!(u8, i64);
integer_from!(u8, isize);
integer_from!(u8, u128);
integer_from!(u8, u16);
integer_from!(u8, u32);
integer_from!(u8, u64);
integer_from!(u8, usize);
integer_from!(usize, i128);
integer_from!(usize, u128);
integer_from!(usize, u64);

@cfg(target.pointer_width == 64)
integer_from!(i64, isize);
@cfg(target.pointer_width == 64)
integer_from!(u32, isize);
@cfg(target.pointer_width == 64)
integer_from!(u64, usize);

@cfg(target.pointer_width == 32)
integer_from!(isize, i32);
@cfg(target.pointer_width == 32)
integer_from!(usize, i64);
@cfg(target.pointer_width == 32)
integer_from!(usize, u32);

integer_try_from_signed_to_signed!(i128, i16);
integer_try_from_signed_to_signed!(i128, i32);
integer_try_from_signed_to_signed!(i128, i64);
integer_try_from_signed_to_signed!(i128, i8);
integer_try_from_signed_to_signed!(i128, isize);
integer_try_from_signed_to_signed!(i16, i8);
integer_try_from_signed_to_signed!(i32, i16);
integer_try_from_signed_to_signed!(i32, i8);
integer_try_from_signed_to_signed!(i64, i16);
integer_try_from_signed_to_signed!(i64, i32);
integer_try_from_signed_to_signed!(i64, i8);
integer_try_from_signed_to_signed!(isize, i16);
integer_try_from_signed_to_signed!(isize, i8);

@cfg(target.pointer_width == 64)
integer_try_from_signed_to_signed!(isize, i32);
@cfg(target.pointer_width == 32)
integer_try_from_signed_to_signed!(i64, isize);

integer_try_from_signed_to_unsigned!(i128, u128);
integer_try_from_signed_to_unsigned!(i128, u16);
integer_try_from_signed_to_unsigned!(i128, u32);
integer_try_from_signed_to_unsigned!(i128, u64);
integer_try_from_signed_to_unsigned!(i128, u8);
integer_try_from_signed_to_unsigned!(i128, usize);
integer_try_from_signed_to_unsigned!(i16, u128);
integer_try_from_signed_to_unsigned!(i16, u16);
integer_try_from_signed_to_unsigned!(i16, u32);
integer_try_from_signed_to_unsigned!(i16, u64);
integer_try_from_signed_to_unsigned!(i16, u8);
integer_try_from_signed_to_unsigned!(i16, usize);
integer_try_from_signed_to_unsigned!(i32, u128);
integer_try_from_signed_to_unsigned!(i32, u16);
integer_try_from_signed_to_unsigned!(i32, u32);
integer_try_from_signed_to_unsigned!(i32, u64);
integer_try_from_signed_to_unsigned!(i32, u8);
integer_try_from_signed_to_unsigned!(i32, usize);
integer_try_from_signed_to_unsigned!(i64, u128);
integer_try_from_signed_to_unsigned!(i64, u16);
integer_try_from_signed_to_unsigned!(i64, u32);
integer_try_from_signed_to_unsigned!(i64, u64);
integer_try_from_signed_to_unsigned!(i64, u8);
integer_try_from_signed_to_unsigned!(i64, usize);
integer_try_from_signed_to_unsigned!(i8, u128);
integer_try_from_signed_to_unsigned!(i8, u16);
integer_try_from_signed_to_unsigned!(i8, u32);
integer_try_from_signed_to_unsigned!(i8, u64);
integer_try_from_signed_to_unsigned!(i8, u8);
integer_try_from_signed_to_unsigned!(i8, usize);
integer_try_from_signed_to_unsigned!(isize, u128);
integer_try_from_signed_to_unsigned!(isize, u16);
integer_try_from_signed_to_unsigned!(isize, u32);
integer_try_from_signed_to_unsigned!(isize, u64);
integer_try_from_signed_to_unsigned!(isize, u8);
integer_try_from_signed_to_unsigned!(isize, usize);

integer_try_from_unsigned!(u128, i128);
integer_try_from_unsigned!(u128, i16);
integer_try_from_unsigned!(u128, i32);
integer_try_from_unsigned!(u128, i64);
integer_try_from_unsigned!(u128, i8);
integer_try_from_unsigned!(u128, isize);
integer_try_from_unsigned!(u128, u16);
integer_try_from_unsigned!(u128, u32);
integer_try_from_unsigned!(u128, u64);
integer_try_from_unsigned!(u128, u8);
integer_try_from_unsigned!(u128, usize);
integer_try_from_unsigned!(u16, i16);
integer_try_from_unsigned!(u16, i8);
integer_try_from_unsigned!(u16, u8);
integer_try_from_unsigned!(u32, i16);
integer_try_from_unsigned!(u32, i32);
integer_try_from_unsigned!(u32, i8);
integer_try_from_unsigned!(u32, u16);
integer_try_from_unsigned!(u32, u8);
integer_try_from_unsigned!(u64, i16);
integer_try_from_unsigned!(u64, i32);
integer_try_from_unsigned!(u64, i64);
integer_try_from_unsigned!(u64, i8);
integer_try_from_unsigned!(u64, isize);
integer_try_from_unsigned!(u64, u16);
integer_try_from_unsigned!(u64, u32);
integer_try_from_unsigned!(u64, u8);
integer_try_from_unsigned!(u8, i8);
integer_try_from_unsigned!(usize, i16);
integer_try_from_unsigned!(usize, i32);
integer_try_from_unsigned!(usize, i8);
integer_try_from_unsigned!(usize, isize);
integer_try_from_unsigned!(usize, u16);
integer_try_from_unsigned!(usize, u8);

@cfg(target.pointer_width == 64)
integer_try_from_unsigned!(usize, i64);
@cfg(target.pointer_width == 64)
integer_try_from_unsigned!(usize, u32);
@cfg(target.pointer_width == 32)
integer_try_from_unsigned!(u32, isize);
@cfg(target.pointer_width == 32)
integer_try_from_unsigned!(u64, usize);

impl From<bool> for u8 {
  /// Encodes `false` as zero and `true` as one.
  func from(value: bool) -> u8 {
    if value { 1u8 } else { 0u8 }
  }
}

impl From<bool> for i32 {
  /// Encodes `false` as zero and `true` as one.
  func from(value: bool) -> i32 {
    if value { 1i32 } else { 0i32 }
  }
}

impl From<f32> for f64 {
  /// Widens a float exactly, preserving signed zero and NaN.
  func from(value: f32) -> f64 {
    value as f64
  }
}

impl From<char> for u32 {
  /// Returns the Unicode scalar value of the character.
  func from(value: char) -> u32 {
    value.to_u32()
  }
}

impl From<u8> for char {
  /// Maps every Latin-1 byte to the same Unicode scalar value.
  func from(value: u8) -> char {
    char::encode_scalar(value as u32)
  }
}

impl TryFrom<u32> for char {
  type Error = CharTryFromError;

  /// Builds a character for a Unicode scalar value; rejects surrogates and
  /// code points above `U+10FFFF`.
  func try_from(value: u32) -> Result<char, CharTryFromError> {
    match char::from_u32_checked(value) {
      Option::Some(scalar) => Result::Ok(scalar),
      Option::None => Result::Err(CharTryFromError::new()),
    }
  }
}

impl TryFrom<char> for u8 {
  type Error = CharTryFromError;

  /// Converts a code point up to `U+00FF` into one byte.
  func try_from(value: char) -> Result<u8, CharTryFromError> {
    let code = value.to_u32();
    if code <= u8::MAX as u32 {
      return Result::Ok(code as u8);
    }
    Result::Err(CharTryFromError::new())
  }
}

impl TryFrom<char> for u16 {
  type Error = CharTryFromError;

  /// Converts a code point up to `U+FFFF` into one code unit.
  func try_from(value: char) -> Result<u16, CharTryFromError> {
    let code = value.to_u32();
    if code <= u16::MAX as u32 {
      return Result::Ok(code as u16);
    }
    Result::Err(CharTryFromError::new())
  }
}

float_to_signed!(f32, i8);
float_to_signed!(f32, i16);
float_to_signed!(f32, i32);
float_to_signed!(f32, i64);
float_to_signed!(f32, i128);
@cfg(target.pointer_width == 32)
float_to_signed!(f32, isize);
@cfg(target.pointer_width == 64)
float_to_signed!(f32, isize);
float_to_unsigned!(f32, u8);
float_to_unsigned!(f32, u16);
float_to_unsigned!(f32, u32);
float_to_unsigned!(f32, u64);
float_to_unsigned!(f32, u128);
@cfg(target.pointer_width == 32)
float_to_unsigned!(f32, usize);
@cfg(target.pointer_width == 64)
float_to_unsigned!(f32, usize);

float_to_signed!(f64, i8);
float_to_signed!(f64, i16);
float_to_signed!(f64, i32);
float_to_signed!(f64, i64);
float_to_signed!(f64, i128);
@cfg(target.pointer_width == 32)
float_to_signed!(f64, isize);
@cfg(target.pointer_width == 64)
float_to_signed!(f64, isize);
float_to_unsigned!(f64, u8);
float_to_unsigned!(f64, u16);
float_to_unsigned!(f64, u32);
float_to_unsigned!(f64, u64);
float_to_unsigned!(f64, u128);
@cfg(target.pointer_width == 32)
float_to_unsigned!(f64, usize);
@cfg(target.pointer_width == 64)
float_to_unsigned!(f64, usize);
