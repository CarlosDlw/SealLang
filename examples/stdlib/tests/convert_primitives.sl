// Focused primitive conversion coverage: integer boundaries, character
// scalar values, float-to-integer limits, and pointer-width cfg branches.

use core::convert::From;
use core::convert::TryFrom;
use core::convert::TryFromFloatError;
use core::convert::TryFromIntError;

func widened<S, T: From<S>>(value: S) -> T {
  T::from(value)
}

test func integer_widening_preserves_boundaries() {
  let a: i16 = widened(-128i8);
  let b: i32 = widened(127i8);
  let c: i32 = widened(65535u16);
  let d: i64 = widened(4294967295u32);
  let e: i128 = widened(9223372036854775807i64);
  let f: u128 = widened(18446744073709551615u64);
  let g: i64 = widened(-128i8);
  let h: i128 = widened(-9223372036854775808i64);
  let i: isize = widened(-128i8);
  assert_eq!(a, -128i16);
  assert_eq!(b, 127i32);
  assert_eq!(c, 65535i32);
  assert_eq!(d, 4294967295i64);
  assert_eq!(e, 9223372036854775807i128);
  assert_eq!(f, 18446744073709551615u128);
  assert_eq!(g, -128i64);
  assert_eq!(h, -9223372036854775808i128);
  assert_eq!(i, -128isize);
}

@cfg(target.pointer_width == 64)
test func pointer_width_64_widening() {
  let from_i64: isize = widened(-9223372036854775808i64);
  let from_u32: isize = widened(4294967295u32);
  let from_u64: usize = widened(18446744073709551615u64);
  assert_eq!(from_i64, -9223372036854775808isize);
  assert_eq!(from_u32, 4294967295isize);
  assert_eq!(from_u64, 18446744073709551615usize);
}

test func integer_try_from_bounds() {
  let ok_i8: Result<i8, TryFromIntError> = try_from_collect(127i16);
  assert_eq!(ok_i8.unwrap(), 127i8);
  let bad_i8: Result<i8, TryFromIntError> = try_from_collect(128i16);
  assert(bad_i8.is_err());
  let bad_low: Result<i8, TryFromIntError> = try_from_collect(-129i16);
  assert(bad_low.is_err());
  let zero_i8: Result<i8, TryFromIntError> = try_from_collect(0i16);
  assert_eq!(zero_i8.unwrap(), 0i8);

  let ok_u8: Result<u8, TryFromIntError> = try_from_collect(255u16);
  assert_eq!(ok_u8.unwrap(), 255u8);
  let bad_u8: Result<u8, TryFromIntError> = try_from_collect(256u16);
  assert(bad_u8.is_err());
  let neg_u8: Result<u8, TryFromIntError> = try_from_collect(-1i16);
  assert(neg_u8.is_err());

  let signed_u8: Result<u8, TryFromIntError> = try_from_collect(127i32);
  assert_eq!(signed_u8.unwrap(), 127u8);
  let max_u64: Result<u64, TryFromIntError> = try_from_collect(18446744073709551615u128);
  assert_eq!(max_u64.unwrap(), 18446744073709551615u64);
  let overflow_u64: Result<u64, TryFromIntError> = try_from_collect(18446744073709551616u128);
  assert(overflow_u64.is_err());

  let signed_max: Result<i64, TryFromIntError> = try_from_collect(9223372036854775807u64);
  assert_eq!(signed_max.unwrap(), 9223372036854775807i64);
  let signed_fail: Result<i64, TryFromIntError> = try_from_collect(9223372036854775808u64);
  assert(signed_fail.is_err());

  let unsigned_max: Result<u128, TryFromIntError> = try_from_collect(170141183460469231731687303715884105727i128);
  assert_eq!(unsigned_max.unwrap(), 170141183460469231731687303715884105727u128);
  let unsigned_fail: Result<u128, TryFromIntError> = try_from_collect(-1i128);
  assert(unsigned_fail.is_err());
}

@cfg(target.pointer_width == 64)
test func pointer_width_64_narrowing() {
  let smaller_i32: Result<i32, TryFromIntError> = try_from_collect(-2147483648isize);
  assert_eq!(smaller_i32.unwrap(), -2147483648i32);
  let overflow_i32: Result<i32, TryFromIntError> = try_from_collect(-2147483649isize);
  assert(overflow_i32.is_err());
  let smaller_u32: Result<u32, TryFromIntError> = try_from_collect(4294967295usize);
  assert_eq!(smaller_u32.unwrap(), 4294967295u32);
  let overflow_u32: Result<u32, TryFromIntError> = try_from_collect(4294967296usize);
  assert(overflow_u32.is_err());
}

func try_from_collect<S, T: TryFrom<S, Error = TryFromIntError>>(
  value: S,
) -> Result<T, TryFromIntError> {
  T::try_from(value)
}

test func bool_char_and_float_widening() {
  let false_byte: u8 = widened(false);
  let true_word: i32 = widened(true);
  assert_eq!(false_byte, 0u8);
  assert_eq!(true_word, 1i32);

  let nul: char = widened(0u8);
  let ascii: char = widened(65u8);
  let latin1: char = widened(255u8);
  assert_eq!(nul, '\0');
  assert_eq!(ascii, 'A');
  assert_eq!(latin1, '\u{ff}');
  let scalar: u32 = widened('\u{10ffff}');
  assert_eq!(scalar, 0x10ffffu32);

  let exact: f64 = widened(1.5f32);
  let signed_zero: f64 = widened(-0.0f32);
  let nan: f64 = widened(f32::from_bits(0x7fc00000u32));
  assert_eq!(exact.to_bits(), 1.5f64.to_bits());
  assert_eq!(signed_zero.to_bits(), 0x8000000000000000u64);
  assert(nan.is_nan());
}

test func character_try_from_scalar_values() {
  let nul = char::try_from(0u32);
  assert_eq!(nul.unwrap(), '\0');
  let before = char::try_from(0xd7ffu32);
  assert_eq!(before.unwrap(), '\u{d7ff}');
  assert(char::try_from(0xd800u32).is_err());
  assert(char::try_from(0xdfffu32).is_err());
  let after = char::try_from(0xe000u32);
  assert_eq!(after.unwrap(), '\u{e000}');
  let max = char::try_from(0x10ffffu32);
  assert_eq!(max.unwrap(), '\u{10ffff}');
  assert(char::try_from(0x110000u32).is_err());

  let byte = u8::try_from('A');
  assert_eq!(byte.unwrap(), 65u8);
  let byte_max = u8::try_from('\u{ff}');
  assert_eq!(byte_max.unwrap(), 255u8);
  assert(u8::try_from('\u{100}').is_err());
  let unit = u16::try_from('\u{ffff}');
  assert_eq!(unit.unwrap(), 0xffffu16);
  assert(u16::try_from('\u{10000}').is_err());
}

func float_to_i8(value: f64) -> Result<i8, TryFromFloatError> {
  i8::try_from(value)
}

func float_to_u8(value: f64) -> Result<u8, TryFromFloatError> {
  u8::try_from(value)
}

func float_to_u32(value: f64) -> Result<u32, TryFromFloatError> {
  u32::try_from(value)
}

func float_to_i128(value: f64) -> Result<i128, TryFromFloatError> {
  i128::try_from(value)
}

func float_to_u128(value: f64) -> Result<u128, TryFromFloatError> {
  u128::try_from(value)
}

test func float_integer_boundaries_and_errors() {
  let not_finite = TryFromFloatError::NotFinite;
  let overflow = TryFromFloatError::Overflow;

  let nan = f64::from_bits(0x7ff8000000000000u64);
  let pos_inf = f64::from_bits(0x7ff0000000000000u64);
  let neg_inf = f64::from_bits(0xfff0000000000000u64);
  assert_eq!(float_to_i8(nan).unwrap_err(), not_finite);
  assert_eq!(float_to_i8(pos_inf).unwrap_err(), not_finite);
  assert_eq!(float_to_i8(neg_inf).unwrap_err(), not_finite);

  assert_eq!(float_to_i8(0.0).unwrap(), 0i8);
  assert_eq!(float_to_u8(-0.0).unwrap(), 0u8);
  assert_eq!(float_to_i8(0.9).unwrap(), 0i8);
  assert_eq!(float_to_i8(-0.9).unwrap(), 0i8);
  assert_eq!(float_to_u8(0.9).unwrap(), 0u8);
  assert_eq!(float_to_u8(-0.9).unwrap_err(), overflow);

  assert_eq!(float_to_i8(-128.0).unwrap(), -128i8);
  assert_eq!(float_to_i8(127.999999).unwrap(), 127i8);
  assert_eq!(float_to_i8(128.0).unwrap_err(), overflow);
  assert_eq!(float_to_i8(-129.0).unwrap_err(), overflow);
  assert_eq!(float_to_u8(255.999999).unwrap(), 255u8);
  assert_eq!(float_to_u8(256.0).unwrap_err(), overflow);
  assert_eq!(float_to_u32(4294967295.999999).unwrap(), 4294967295u32);
  assert_eq!(float_to_u32(4294967296.0).unwrap_err(), overflow);
  assert_eq!(float_to_i128(170141183460469231731687303715884105728.0).unwrap_err(), overflow);
  assert_eq!(float_to_u128(-1.0).unwrap_err(), overflow);
  assert_eq!(float_to_u128(f64::MAX).unwrap_err(), overflow);
}
