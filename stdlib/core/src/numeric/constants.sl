//! Numeric primitive associated constants.
//!
//! Every integer and floating-point primitive exposes its range and storage
//! width through inherent associated constants. Pointer-sized integers select
//! their values from the target pointer width at compile time.

module numeric;

impl i8 {
  /// The smallest value representable by `i8`.
  const MIN: i8 = -128;

  /// The largest value representable by `i8`.
  const MAX: i8 = 127;

  /// The width of `i8` in bits.
  const BITS: u32 = 8;

  /// Legacy alias for `i8::MIN`.
  public const func min_value() -> i8 { Self::MIN }

  /// Legacy alias for `i8::MAX`.
  public const func max_value() -> i8 { Self::MAX }
}

impl i16 {
  /// The smallest value representable by `i16`.
  const MIN: i16 = -32_768;

  /// The largest value representable by `i16`.
  const MAX: i16 = 32_767;

  /// The width of `i16` in bits.
  const BITS: u32 = 16;

  /// Legacy alias for `i16::MIN`.
  public const func min_value() -> i16 { Self::MIN }

  /// Legacy alias for `i16::MAX`.
  public const func max_value() -> i16 { Self::MAX }
}

impl i32 {
  /// The smallest value representable by `i32`.
  const MIN: i32 = -2_147_483_648;

  /// The largest value representable by `i32`.
  const MAX: i32 = 2_147_483_647;

  /// The width of `i32` in bits.
  const BITS: u32 = 32;

  /// Legacy alias for `i32::MIN`.
  public const func min_value() -> i32 { Self::MIN }

  /// Legacy alias for `i32::MAX`.
  public const func max_value() -> i32 { Self::MAX }
}

impl i64 {
  /// The smallest value representable by `i64`.
  const MIN: i64 = -9_223_372_036_854_775_808;

  /// The largest value representable by `i64`.
  const MAX: i64 = 9_223_372_036_854_775_807;

  /// The width of `i64` in bits.
  const BITS: u32 = 64;

  /// Legacy alias for `i64::MIN`.
  public const func min_value() -> i64 { Self::MIN }

  /// Legacy alias for `i64::MAX`.
  public const func max_value() -> i64 { Self::MAX }
}

impl i128 {
  /// The smallest value representable by `i128`.
  const MIN: i128 = -170_141_183_460_469_231_731_687_303_715_884_105_728;

  /// The largest value representable by `i128`.
  const MAX: i128 = 170_141_183_460_469_231_731_687_303_715_884_105_727;

  /// The width of `i128` in bits.
  const BITS: u32 = 128;

  /// Legacy alias for `i128::MIN`.
  public const func min_value() -> i128 { Self::MIN }

  /// Legacy alias for `i128::MAX`.
  public const func max_value() -> i128 { Self::MAX }
}

@cfg(target.pointer_width == 32)
impl isize {
  /// The smallest value representable by `isize` on a 32-bit target.
  const MIN: isize = -2_147_483_648;

  /// The largest value representable by `isize` on a 32-bit target.
  const MAX: isize = 2_147_483_647;

  /// The target pointer width in bits.
  const BITS: u32 = 32;

  /// Legacy alias for `isize::MIN`.
  public const func min_value() -> isize { Self::MIN }

  /// Legacy alias for `isize::MAX`.
  public const func max_value() -> isize { Self::MAX }
}

@cfg(target.pointer_width == 64)
impl isize {
  /// The smallest value representable by `isize` on a 64-bit target.
  const MIN: isize = -9_223_372_036_854_775_808;

  /// The largest value representable by `isize` on a 64-bit target.
  const MAX: isize = 9_223_372_036_854_775_807;

  /// The target pointer width in bits.
  const BITS: u32 = 64;

  /// Legacy alias for `isize::MIN`.
  public const func min_value() -> isize { Self::MIN }

  /// Legacy alias for `isize::MAX`.
  public const func max_value() -> isize { Self::MAX }
}

impl u8 {
  /// The smallest value representable by `u8`.
  const MIN: u8 = 0;

  /// The largest value representable by `u8`.
  const MAX: u8 = 255;

  /// The width of `u8` in bits.
  const BITS: u32 = 8;

  /// Legacy alias for `u8::MIN`.
  public const func min_value() -> u8 { Self::MIN }

  /// Legacy alias for `u8::MAX`.
  public const func max_value() -> u8 { Self::MAX }
}

impl u16 {
  /// The smallest value representable by `u16`.
  const MIN: u16 = 0;

  /// The largest value representable by `u16`.
  const MAX: u16 = 65_535;

  /// The width of `u16` in bits.
  const BITS: u32 = 16;

  /// Legacy alias for `u16::MIN`.
  public const func min_value() -> u16 { Self::MIN }

  /// Legacy alias for `u16::MAX`.
  public const func max_value() -> u16 { Self::MAX }
}

impl u32 {
  /// The smallest value representable by `u32`.
  const MIN: u32 = 0;

  /// The largest value representable by `u32`.
  const MAX: u32 = 4_294_967_295;

  /// The width of `u32` in bits.
  const BITS: u32 = 32;

  /// Legacy alias for `u32::MIN`.
  public const func min_value() -> u32 { Self::MIN }

  /// Legacy alias for `u32::MAX`.
  public const func max_value() -> u32 { Self::MAX }
}

impl u64 {
  /// The smallest value representable by `u64`.
  const MIN: u64 = 0;

  /// The largest value representable by `u64`.
  const MAX: u64 = 18_446_744_073_709_551_615;

  /// The width of `u64` in bits.
  const BITS: u32 = 64;

  /// Legacy alias for `u64::MIN`.
  public const func min_value() -> u64 { Self::MIN }

  /// Legacy alias for `u64::MAX`.
  public const func max_value() -> u64 { Self::MAX }
}

impl u128 {
  /// The smallest value representable by `u128`.
  const MIN: u128 = 0;

  /// The largest value representable by `u128`.
  const MAX: u128 = 340_282_366_920_938_463_463_374_607_431_768_211_455;

  /// The width of `u128` in bits.
  const BITS: u32 = 128;

  /// Legacy alias for `u128::MIN`.
  public const func min_value() -> u128 { Self::MIN }

  /// Legacy alias for `u128::MAX`.
  public const func max_value() -> u128 { Self::MAX }
}

@cfg(target.pointer_width == 32)
impl usize {
  /// The smallest value representable by `usize` on a 32-bit target.
  const MIN: usize = 0;

  /// The largest value representable by `usize` on a 32-bit target.
  const MAX: usize = 4_294_967_295;

  /// The target pointer width in bits.
  const BITS: u32 = 32;

  /// Legacy alias for `usize::MIN`.
  public const func min_value() -> usize { Self::MIN }

  /// Legacy alias for `usize::MAX`.
  public const func max_value() -> usize { Self::MAX }
}

@cfg(target.pointer_width == 64)
impl usize {
  /// The smallest value representable by `usize` on a 64-bit target.
  const MIN: usize = 0;

  /// The largest value representable by `usize` on a 64-bit target.
  const MAX: usize = 18_446_744_073_709_551_615;

  /// The target pointer width in bits.
  const BITS: u32 = 64;

  /// Legacy alias for `usize::MIN`.
  public const func min_value() -> usize { Self::MIN }

  /// Legacy alias for `usize::MAX`.
  public const func max_value() -> usize { Self::MAX }
}

impl f32 {
  /// The most negative finite value representable by `f32`.
  const MIN: f32 = -3.4028235e38f32;

  /// The largest finite value representable by `f32`.
  const MAX: f32 = 3.4028235e38f32;

  /// The storage width of `f32` in bits.
  const BITS: u32 = 32;
}

impl f64 {
  /// The most negative finite value representable by `f64`.
  const MIN: f64 = -1.7976931348623157e308f64;

  /// The largest finite value representable by `f64`.
  const MAX: f64 = 1.7976931348623157e308f64;

  /// The storage width of `f64` in bits.
  const BITS: u32 = 64;
}
