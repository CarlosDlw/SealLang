// Extended integer methods: wrapping, saturating, overflow and carrying
// arithmetic, bit inspection, byte order, ASCII helpers, and integer roots and
// logarithms, at compile time and at run time.

const ABS: u8 = 10u8.abs_diff(200u8);
const MID: u8 = 250u8.midpoint(255u8);
const POW: u8 = 2u8.pow(8u32);
const SQRT: u8 = 200u8.isqrt();
const EUCLID_Q: i8 = (-7i8).div_euclid(4i8);
const EUCLID_R: i8 = (-7i8).rem_euclid(4i8);
const CEIL: i8 = 7i8.div_ceil(4i8);
const NEXT_MULTIPLE: u8 = 17u8.next_multiple_of(8u8);
const MULTIPLE_ZERO: bool = 0u8.is_multiple_of(0u8);
const NEXT_POWER: u8 = 129u8.next_power_of_two();
const ZERO_BITS: u32 = 0u8.count_zeros();
const LEADING_ONES: u32 = 128u8.leading_ones();
const TRAILING_ONES: u32 = 7u8.trailing_ones();
const WIDTH: u32 = 200u8.bit_width();
const HIGHEST: u8 = 200u8.isolate_highest_one();
const LOWEST: u8 = 200u8.isolate_lowest_one();
const REVERSED: u8 = 0x12u8.reverse_bits();
const UNBOUNDED_LEFT: u8 = 1u8.unbounded_shl(8u32);
const UNBOUNDED_RIGHT: i8 = (-2i8).unbounded_shr(8u32);
const SWAPPED: u16 = 0x1234u16.to_be();
const LITTLE_BYTES: [u8; 2] = 0x1234u16.to_le_bytes();
const FROM_LITTLE: u16 = 0u16.from_le_bytes([0x34u8, 0x12u8]);
const CARRY: (u8, bool) = 250u8.carrying_add(10u8, true);
const BORROW: (u8, bool) = 3u8.borrowing_sub(5u8, false);
const PRODUCT: (u8, u8) = 200u8.carrying_mul(20u8, 3u8);
const PRODUCT_ADD: (u8, u8) = 200u8.carrying_mul_add(20u8, 3u8, 4u8);
const SIGNED_ADD: u8 = 250u8.wrapping_add_signed(-10i8);
const SATURATED_HIGH: u8 = 250u8.saturating_add_signed(10i8);
const SATURATED_LOW: u8 = 5u8.saturating_sub_signed(10i8);
const SATURATED_DIV: i8 = (-128i8).saturating_div(-1i8);
const SATURATED_POW: u8 = 4u8.saturating_pow(4u32);
const SHIFT_OVERFLOW: (u8, bool) = 200u8.overflowing_shl(10u32);
const LOG10: u32 = 1000u32.ilog10();
const LOG2: u32 = 8u8.ilog2();
const ASCII_LETTER: bool = 65u8.is_ascii_alphabetic();
const TO_UPPER: u8 = 97u8.to_ascii_uppercase();
const IGNORED_CASE: bool = 65u8.eq_ignore_ascii_case(97u8);
const UNCHECKED: u8 = unsafe { 10u8.unchecked_add(20u8) };

func main() -> i32 {
  if ABS != 190u8 || MID != 252u8 || POW != 0u8 || SQRT != 14u8 {
    return 1;
  }
  if EUCLID_Q != -2i8 || EUCLID_R != 1i8 || CEIL != 2i8 {
    return 2;
  }
  if NEXT_MULTIPLE != 24u8 || !MULTIPLE_ZERO || NEXT_POWER != 0u8 {
    return 3;
  }
  if ZERO_BITS != 8u32 || LEADING_ONES != 1u32 || TRAILING_ONES != 3u32 || WIDTH != 8u32 {
    return 4;
  }
  if HIGHEST != 128u8 || LOWEST != 8u8 || REVERSED != 0x48u8 {
    return 5;
  }
  if UNBOUNDED_LEFT != 0u8 || UNBOUNDED_RIGHT != -1i8 {
    return 6;
  }
  if SWAPPED != 0x3412u16 || LITTLE_BYTES[0] != 0x34u8 || LITTLE_BYTES[1] != 0x12u8 {
    return 7;
  }
  if FROM_LITTLE != 0x1234u16 {
    return 8;
  }
  if CARRY.0 != 5u8 || !CARRY.1 || BORROW.0 != 254u8 || !BORROW.1 {
    return 9;
  }
  if PRODUCT.0 != 163u8 || PRODUCT.1 != 15u8 {
    return 10;
  }
  if PRODUCT_ADD.0 != 167u8 || PRODUCT_ADD.1 != 15u8 {
    return 11;
  }
  if SIGNED_ADD != 240u8 || SATURATED_HIGH != 255u8 || SATURATED_LOW != 0u8 {
    return 12;
  }
  if SATURATED_DIV != 127i8 || SATURATED_POW != 255u8 {
    return 13;
  }
  if SHIFT_OVERFLOW.0 != 32u8 || !SHIFT_OVERFLOW.1 {
    return 14;
  }
  if LOG10 != 3u32 || LOG2 != 3u32 || !ASCII_LETTER || TO_UPPER != 65u8 || !IGNORED_CASE {
    return 15;
  }
  if UNCHECKED != 30u8 {
    return 16;
  }

  let mut lower = 65u8;
  lower.make_ascii_lowercase();
  let mut upper = 97u8;
  upper.make_ascii_uppercase();
  if lower != 97u8 || upper != 65u8 {
    return 17;
  }
  if 10u8.abs_diff(200u8) != 190u8 || 250u8.midpoint(255u8) != 252u8 {
    return 18;
  }
  if 2u8.pow(8u32) != 0u8 || 255u8.isqrt() != 15u8 {
    return 19;
  }
  if (-7i8).div_euclid(4i8) != -2i8 || (-7i8).rem_euclid(4i8) != 1i8 || 7i8.div_ceil(4i8) != 2i8 {
    return 20;
  }
  if 17u8.next_multiple_of(8u8) != 24u8 || 8u8.is_multiple_of(0u8) {
    return 21;
  }
  if 128u8.next_power_of_two() != 128u8 || !128u8.is_power_of_two() {
    return 22;
  }
  if 3u8.count_zeros() != 6u32 || 128u8.leading_ones() != 1u32 || 7u8.trailing_ones() != 3u32 {
    return 23;
  }
  if 200u8.bit_width() != 8u32 || 0u8.isolate_highest_one() != 0u8 || 200u8.isolate_lowest_one() != 8u8 {
    return 24;
  }
  if 0x12u8.reverse_bits() != 0x48u8 || 1u8.unbounded_shl(8u32) != 0u8 || (-2i8).unbounded_shr(8u32) != -1i8 {
    return 25;
  }
  if 0x1234u16.to_be() != 0x3412u16 || 0x1234u16.from_be() != 0x3412u16 {
    return 26;
  }
  let bytes = 0x1234u32.to_le_bytes();
  if bytes[0] != 0x34u8 || 0u32.from_le_bytes([0x78u8, 0x56u8, 0x34u8, 0x12u8]) != 0x12345678u32 {
    return 27;
  }
  let carry = 250u8.carrying_add(10u8, true);
  if carry.0 != 5u8 || !carry.1 {
    return 28;
  }
  let borrow = 3u8.borrowing_sub(5u8, false);
  if borrow.0 != 254u8 || !borrow.1 {
    return 29;
  }
  let product = 200u8.carrying_mul(20u8, 3u8);
  if product.0 != 163u8 || product.1 != 15u8 {
    return 30;
  }
  let product_add = 200u8.carrying_mul_add(20u8, 3u8, 4u8);
  if product_add.0 != 167u8 || product_add.1 != 15u8 {
    return 31;
  }
  if 250u8.wrapping_add_signed(-10i8) != 240u8 || 5u8.wrapping_sub_signed(-10i8) != 15u8 {
    return 32;
  }
  if 250u8.saturating_add_signed(10i8) != 255u8 || 5u8.saturating_add_signed(-10i8) != 0u8 {
    return 33;
  }
  if 5u8.saturating_sub_signed(10i8) != 0u8 || 5u8.saturating_sub_signed(-10i8) != 15u8 {
    return 34;
  }
  if (-128i8).saturating_div(-1i8) != 127i8 || 4u8.saturating_pow(4u32) != 255u8 {
    return 35;
  }
  let shifted = 200u8.overflowing_shl(10u32);
  if shifted.0 != 32u8 || !shifted.1 {
    return 36;
  }
  if 1000u32.ilog10() != 3u32 || 8u8.ilog2() != 3u32 || 100u32.ilog(10u32) != 2u32 {
    return 37;
  }
  if !65u8.is_ascii_alphabetic() || 97u8.to_ascii_uppercase() != 65u8 || !65u8.eq_ignore_ascii_case(97u8) {
    return 38;
  }
  if 128u8.is_ascii() || !127u8.is_ascii_control() || !33u8.is_ascii_punctuation() {
    return 39;
  }
  if unsafe { 10u8.unchecked_add(20u8) } != 30u8 {
    return 40;
  }
  if 255u8.strict_add(0u8) != 255u8 || 3u8.strict_shl(2u32) != 12u8 {
    return 41;
  }
  42
}
