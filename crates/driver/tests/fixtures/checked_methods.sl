// Runtime and compile-time coverage for the Option-returning integer methods.
// Every branch returns a distinct failure code so a failing check names the
// method group without extra logging.

const CONST_ADD: Option<u8> = 10u8.checked_add(20u8);
const CONST_ADD_OVERFLOW: Option<u8> = 250u8.checked_add(10u8);
const CONST_SUB: Option<i8> = (-100i8).checked_sub(-20i8);
const CONST_DIV: Option<i8> = i8::MIN.checked_div(-1i8);
const CONST_POW: Option<u8> = 2u8.checked_pow(7u32);
const CONST_NEXT_MULTIPLE: Option<i8> = (-17i8).checked_next_multiple_of(8i8);
const CONST_NEXT_MULTIPLE_SIGNED: i8 = (-7i8).next_multiple_of(-4i8);
const CONST_SIGNED_DIFF: Option<i8> = 0u8.checked_signed_diff(128u8);
const CONST_WIDE: Option<u128> = u128::MAX.checked_add(1u128);
const CONST_ASHIFT: Option<u8> = 1u8.checked_shl(7u32);
const CONST_NEXT_POWER: Option<u16> = 300u16.checked_next_power_of_two();

func runtime_u8_arithmetic() -> i32 {
  if 250u8.checked_add(10u8) != Option::None {
    return 1;
  }
  if 10u8.checked_add(20u8) != Option::Some(30u8) || 255u8.checked_add(0u8) != Option::Some(255u8) {
    return 2;
  }
  if 250u8.checked_add_signed(-10i8) != Option::Some(240u8)
    || 255u8.checked_add_signed(-1i8) != Option::Some(254u8)
    || 0u8.checked_add_signed(127i8) != Option::Some(127u8)
    || 10u8.checked_add_signed(-20i8) != Option::None
    || 0u8.checked_add_signed(-1i8) != Option::None
  {
    return 3;
  }
  if 10u8.checked_sub(20u8) != Option::None
    || 20u8.checked_sub(10u8) != Option::Some(10u8)
    || 0u8.checked_sub(0u8) != Option::Some(0u8)
  {
    return 4;
  }
  if 5u8.checked_sub_signed(-10i8) != Option::Some(15u8)
    || 0u8.checked_sub_signed(-1i8) != Option::Some(1u8)
    || 5u8.checked_sub_signed(10i8) != Option::None
    || 255u8.checked_sub_signed(-1i8) != Option::None
  {
    return 5;
  }
  if 16u8.checked_mul(16u8) != Option::None
    || 15u8.checked_mul(17u8) != Option::Some(255u8)
    || 0u8.checked_mul(255u8) != Option::Some(0u8)
    || 200u8.checked_mul(200u8) != Option::None
  {
    return 6;
  }
  if 10u8.checked_div(0u8) != Option::None
    || 10u8.checked_div_euclid(0u8) != Option::None
    || 10u8.checked_rem(0u8) != Option::None
    || 10u8.checked_rem_euclid(0u8) != Option::None
  {
    return 7;
  }
  if 10u8.checked_div(3u8) != Option::Some(3u8)
    || 10u8.checked_div_euclid(3u8) != Option::Some(3u8)
    || 17u8.checked_rem(5u8) != Option::Some(2u8)
    || 17u8.checked_rem_euclid(5u8) != Option::Some(2u8)
  {
    return 8;
  }
  if 0u8.checked_neg() != Option::Some(0u8)
    || 1u8.checked_neg() != Option::None
    || 255u8.checked_neg() != Option::None
  {
    return 9;
  }
  return 0;
}

func runtime_u8_shifts_powers_and_queries() -> i32 {
  if 1u8.checked_shl(7u32) != Option::Some(128u8)
    || 1u8.checked_shl(8u32) != Option::None
    || 0u8.checked_shl(8u32) != Option::None
    || 1u8.checked_shl(u32::MAX) != Option::None
  {
    return 10;
  }
  if 128u8.checked_shr(7u32) != Option::Some(1u8)
    || 128u8.checked_shr(8u32) != Option::None
    || 1u8.checked_shr(32u32) != Option::None
  {
    return 11;
  }
  if 2u8.checked_pow(7u32) != Option::Some(128u8)
    || 2u8.checked_pow(8u32) != Option::None
    || 0u8.checked_pow(0u32) != Option::Some(1u8)
    || 255u8.checked_pow(0u32) != Option::Some(1u8)
    || 10u8.checked_pow(2u32) != Option::Some(100u8)
    || 10u8.checked_pow(3u32) != Option::None
  {
    return 12;
  }
  if 250u8.checked_next_multiple_of(10u8) != Option::Some(250u8)
    || 251u8.checked_next_multiple_of(10u8) != Option::None
    || 0u8.checked_next_multiple_of(5u8) != Option::Some(0u8)
    || 10u8.checked_next_multiple_of(0u8) != Option::None
    || 1u8.checked_next_multiple_of(128u8) != Option::Some(128u8)
    || 129u8.checked_next_multiple_of(128u8) != Option::None
  {
    return 13;
  }
  if 0u8.checked_next_power_of_two() != Option::Some(1u8)
    || 1u8.checked_next_power_of_two() != Option::Some(1u8)
    || 3u8.checked_next_power_of_two() != Option::Some(4u8)
    || 128u8.checked_next_power_of_two() != Option::Some(128u8)
    || 129u8.checked_next_power_of_two() != Option::None
    || 255u8.checked_next_power_of_two() != Option::None
  {
    return 14;
  }
  if 0u8.checked_signed_diff(0u8) != Option::Some(0i8)
    || 127u8.checked_signed_diff(0u8) != Option::Some(127i8)
    || 128u8.checked_signed_diff(0u8) != Option::None
    || 0u8.checked_signed_diff(127u8) != Option::Some(-127i8)
    || 0u8.checked_signed_diff(128u8) != Option::Some(i8::MIN)
    || 0u8.checked_signed_diff(129u8) != Option::None
    || 255u8.checked_signed_diff(127u8) != Option::None
    || 255u8.checked_signed_diff(128u8) != Option::Some(127i8)
    || 10u8.checked_signed_diff(20u8) != Option::Some(-10i8)
  {
    return 15;
  }
  if 0u8.checked_cast_signed() != Option::Some(0i8)
    || 127u8.checked_cast_signed() != Option::Some(127i8)
    || 128u8.checked_cast_signed() != Option::None
    || 255u8.checked_cast_signed() != Option::None
  {
    return 16;
  }
  if 0u8.checked_ilog(2u8) != Option::None
    || 8u8.checked_ilog(0u8) != Option::None
    || 8u8.checked_ilog(1u8) != Option::None
    || 8u8.checked_ilog(2u8) != Option::Some(3u32)
    || 9u8.checked_ilog(3u8) != Option::Some(2u32)
    || 255u8.checked_ilog(16u8) != Option::Some(1u32)
  {
    return 17;
  }
  if 0u8.checked_ilog2() != Option::None
    || 1u8.checked_ilog2() != Option::Some(0u32)
    || 255u8.checked_ilog2() != Option::Some(7u32)
    || 0u8.checked_ilog10() != Option::None
    || 9u8.checked_ilog10() != Option::Some(0u32)
    || 10u8.checked_ilog10() != Option::Some(1u32)
    || 255u8.checked_ilog10() != Option::Some(2u32)
  {
    return 18;
  }
  if 0u8.highest_one() != Option::None
    || 1u8.highest_one() != Option::Some(0u32)
    || 200u8.highest_one() != Option::Some(7u32)
    || 0u8.lowest_one() != Option::None
    || 1u8.lowest_one() != Option::Some(0u32)
    || 200u8.lowest_one() != Option::Some(3u32)
    || 128u8.lowest_one() != Option::Some(7u32)
  {
    return 19;
  }
  if 12u8.checked_div_exact(4u8) != Option::Some(3u8)
    || 13u8.checked_div_exact(4u8) != Option::None
    || 12u8.checked_div_exact(0u8) != Option::None
    || 0u8.checked_div_exact(5u8) != Option::Some(0u8)
    || 255u8.checked_div_exact(255u8) != Option::Some(1u8)
  {
    return 20;
  }
  return 0;
}

func runtime_signed_i8() -> i32 {
  if 127i8.checked_add(1i8) != Option::None
    || i8::MIN.checked_add(-1i8) != Option::None
    || 100i8.checked_add(20i8) != Option::Some(120i8)
    || (-100i8).checked_add(-20i8) != Option::Some(-120i8)
  {
    return 21;
  }
  if 127i8.checked_sub(-1i8) != Option::None
    || i8::MIN.checked_sub(1i8) != Option::None
    || 100i8.checked_sub(20i8) != Option::Some(80i8)
    || (-100i8).checked_sub(-20i8) != Option::Some(-80i8)
    || i8::MIN.checked_sub(i8::MIN) != Option::Some(0i8)
  {
    return 22;
  }
  if 16i8.checked_mul(8i8) != Option::None
    || (-16i8).checked_mul(8i8) != Option::Some(i8::MIN)
    || (-16i8).checked_mul(9i8) != Option::None
    || 16i8.checked_mul(7i8) != Option::Some(112i8)
    || i8::MIN.checked_mul(-1i8) != Option::None
    || i8::MIN.checked_mul(0i8) != Option::Some(0i8)
  {
    return 23;
  }
  if 10i8.checked_div(0i8) != Option::None
    || i8::MIN.checked_div(-1i8) != Option::None
    || i8::MIN.checked_div(2i8) != Option::Some(-64i8)
    || 127i8.checked_div(-1i8) != Option::Some(-127i8)
    || i8::MIN.checked_div_euclid(-1i8) != Option::None
    || (-7i8).checked_div_euclid(4i8) != Option::Some(-2i8)
    || 7i8.checked_div_euclid(-4i8) != Option::Some(-1i8)
    || 10i8.checked_div_euclid(0i8) != Option::None
  {
    return 24;
  }
  if 10i8.checked_rem(0i8) != Option::None
    || i8::MIN.checked_rem(-1i8) != Option::None
    || 7i8.checked_rem(4i8) != Option::Some(3i8)
    || (-7i8).checked_rem(4i8) != Option::Some(-3i8)
    || 7i8.checked_rem(-4i8) != Option::Some(3i8)
    || 10i8.checked_rem_euclid(0i8) != Option::None
    || i8::MIN.checked_rem_euclid(-1i8) != Option::None
    || (-7i8).checked_rem_euclid(4i8) != Option::Some(1i8)
    || 7i8.checked_rem_euclid(-4i8) != Option::Some(3i8)
  {
    return 25;
  }
  if i8::MIN.checked_neg() != Option::None
    || 127i8.checked_neg() != Option::Some(-127i8)
    || 0i8.checked_neg() != Option::Some(0i8)
    || (-1i8).checked_neg() != Option::Some(1i8)
  {
    return 26;
  }
  if 1i8.checked_shl(6u32) != Option::Some(64i8)
    || 1i8.checked_shl(7u32) != Option::Some(i8::MIN)
    || 1i8.checked_shl(8u32) != Option::None
    || (-1i8).checked_shr(7u32) != Option::Some(-1i8)
    || (-1i8).checked_shr(8u32) != Option::None
    || 0i8.checked_shl(8u32) != Option::None
  {
    return 27;
  }
  if 2i8.checked_pow(6u32) != Option::Some(64i8)
    || 2i8.checked_pow(7u32) != Option::None
    || (-2i8).checked_pow(7u32) != Option::Some(i8::MIN)
    || (-2i8).checked_pow(8u32) != Option::None
    || 0i8.checked_pow(0u32) != Option::Some(1i8)
  {
    return 28;
  }
  if (-17i8).checked_next_multiple_of(8i8) != Option::Some(-16i8)
    || 7i8.checked_next_multiple_of(-4i8) != Option::Some(4i8)
    || 127i8.checked_next_multiple_of(-2i8) != Option::Some(126i8)
    || i8::MIN.checked_next_multiple_of(1i8) != Option::Some(i8::MIN)
    || i8::MIN.checked_next_multiple_of(-1i8) != Option::Some(i8::MIN)
    || i8::MIN.checked_next_multiple_of(2i8) != Option::Some(i8::MIN)
    || i8::MIN.checked_next_multiple_of(3i8) != Option::Some(-126i8)
    || i8::MIN.checked_next_multiple_of(i8::MIN) != Option::Some(i8::MIN)
    || (-127i8).checked_next_multiple_of(i8::MIN) != Option::Some(i8::MIN)
    || 1i8.checked_next_multiple_of(i8::MIN) != Option::Some(0i8)
    || (-1i8).checked_next_multiple_of(i8::MIN) != Option::Some(i8::MIN)
    || 0i8.checked_next_multiple_of(i8::MIN) != Option::Some(0i8)
    || 127i8.checked_next_multiple_of(2i8) != Option::None
    || i8::MIN.checked_next_multiple_of(-3i8) != Option::None
    || 10i8.checked_next_multiple_of(5i8) != Option::Some(10i8)
    || 10i8.checked_next_multiple_of(0i8) != Option::None
  {
    return 29;
  }
  if (-1i8).checked_ilog(2i8) != Option::None
    || 0i8.checked_ilog(2i8) != Option::None
    || 8i8.checked_ilog(0i8) != Option::None
    || 8i8.checked_ilog(1i8) != Option::None
    || 8i8.checked_ilog(-2i8) != Option::None
    || 8i8.checked_ilog(2i8) != Option::Some(3u32)
    || 9i8.checked_ilog(3i8) != Option::Some(2u32)
    || 127i8.checked_ilog(2i8) != Option::Some(6u32)
    || (-1i8).checked_ilog2() != Option::None
    || 0i8.checked_ilog2() != Option::None
    || 1i8.checked_ilog2() != Option::Some(0u32)
    || 127i8.checked_ilog2() != Option::Some(6u32)
    || (-1i8).checked_ilog10() != Option::None
    || 0i8.checked_ilog10() != Option::None
    || 99i8.checked_ilog10() != Option::Some(1u32)
    || 127i8.checked_ilog10() != Option::Some(2u32)
  {
    return 30;
  }
  if 0i8.highest_one() != Option::None
    || (-1i8).highest_one() != Option::Some(7u32)
    || i8::MIN.highest_one() != Option::Some(7u32)
    || 127i8.highest_one() != Option::Some(6u32)
    || 0i8.lowest_one() != Option::None
    || i8::MIN.lowest_one() != Option::Some(7u32)
    || 127i8.lowest_one() != Option::Some(0u32)
  {
    return 31;
  }
  if 12i8.checked_div_exact(4i8) != Option::Some(3i8)
    || (-12i8).checked_div_exact(4i8) != Option::Some(-3i8)
    || 12i8.checked_div_exact(-4i8) != Option::Some(-3i8)
    || 13i8.checked_div_exact(4i8) != Option::None
    || 12i8.checked_div_exact(0i8) != Option::None
    || i8::MIN.checked_div_exact(-1i8) != Option::None
    || i8::MIN.checked_div_exact(1i8) != Option::Some(i8::MIN)
    || i8::MIN.checked_div_exact(2i8) != Option::Some(-64i8)
    || 7i8.checked_div_exact(-2i8) != Option::None
  {
    return 32;
  }
  return 0;
}

func runtime_other_widths() -> i32 {
  if 65535u16.checked_add(1u16) != Option::None
    || 65535u16.checked_next_power_of_two() != Option::None
    || 32768u16.checked_next_power_of_two() != Option::Some(32768u16)
    || u16::MAX.checked_signed_diff(0u16) != Option::None
    || 0u16.checked_signed_diff(32768u16) != Option::Some(i16::MIN)
    || 0u32.checked_ilog2() != Option::None
    || 4294967295u32.checked_ilog10() != Option::Some(9u32)
    || u32::MAX.checked_add_signed(1i32) != Option::None
    || 4294967295u32.checked_cast_signed() != Option::None
    || 18446744073709551615u64.checked_add(1u64) != Option::None
    || u64::MAX.checked_add_signed(-1i64) != Option::Some(18446744073709551614u64)
    || u128::MAX.checked_mul(2u128) != Option::None
    || u128::MAX.checked_next_multiple_of(1u128) != Option::Some(u128::MAX)
  {
    return 33;
  }
  if 32767i16.checked_add(1i16) != Option::None
    || i16::MIN.checked_sub(1i16) != Option::None
    || i16::MIN.checked_div(-1i16) != Option::None
    || i16::MIN.checked_neg() != Option::None
    || (-17i16).checked_next_multiple_of(8i16) != Option::Some(-16i16)
    || i32::MIN.checked_rem(-1i32) != Option::None
    || i32::MIN.checked_div_exact(-1i32) != Option::None
    || 127i64.checked_pow(2u32) != Option::Some(16129i64)
    || i64::MIN.checked_ilog2() != Option::None
    || i128::MIN.checked_add(-1i128) != Option::None
    || 170141183460469231731687303715884105727i128.checked_add(1i128) != Option::None
    || i128::MIN.checked_div(2i128) != Option::Some(-85070591730234615865843651857942052864i128)
    || u128::MAX.checked_next_power_of_two() != Option::None
  {
    return 34;
  }
  if usize::MAX.checked_add(1usize) != Option::None
    || isize::MIN.checked_neg() != Option::None
    || isize::MAX.checked_add(1isize) != Option::None
  {
    return 35;
  }
  if usize::BITS == 64u32 {
    if 18446744073709551615usize.checked_add(0usize) != Option::Some(18446744073709551615usize)
      || 9223372036854775807isize.checked_add(1isize) != Option::None
    {
      return 36;
    }
  } else if 4294967295usize.checked_add(0usize) != Option::Some(4294967295usize) {
    return 36;
  }
  match c_uint::from_str_radix("ffffffff", 16u32) {
    Result::Ok(value) => {
      if value != c_uint::MAX {
        return 37;
      }
    }
    Result::Err(_) => { return 37; }
  }
  match c_int::from_str_radix("-2147483648", 10u32) {
    Result::Ok(value) => {
      if value != i32::MIN {
        return 38;
      }
    }
    Result::Err(_) => { return 38; }
  }
  return 0;
}

func runtime_next_multiple_rounding() -> i32 {
  if (-17i8).next_multiple_of(8i8) != -16i8
    || 7i8.next_multiple_of(-4i8) != 4i8
    || (-7i8).next_multiple_of(-4i8) != -8i8
    || 10i8.next_multiple_of(5i8) != 10i8
    || 127i8.next_multiple_of(2i8) != -128i8
    || (-128i8).next_multiple_of(2i8) != -128i8
    || 127i8.next_multiple_of(-2i8) != 126i8
    || (-128i8).next_multiple_of(-1i8) != -128i8
    || (-128i8).next_multiple_of(-3i8) != 127i8
  {
    return 39;
  }
  return 0;
}

func const_results() -> i32 {
  if CONST_ADD != Option::Some(30u8) || CONST_ADD_OVERFLOW != Option::None {
    return 50;
  }
  if CONST_SUB != Option::Some(-80i8) || CONST_DIV != Option::None {
    return 51;
  }
  if CONST_POW != Option::Some(128u8) || CONST_NEXT_MULTIPLE != Option::Some(-16i8) {
    return 52;
  }
  if CONST_SIGNED_DIFF != Option::Some(i8::MIN) || CONST_WIDE != Option::None {
    return 53;
  }
  if CONST_ASHIFT != Option::Some(128u8) || CONST_NEXT_POWER != Option::Some(512u16) {
    return 54;
  }
  if CONST_NEXT_MULTIPLE_SIGNED != -8i8 {
    return 55;
  }
  return 0;
}

func main() -> i32 {
  let first = runtime_u8_arithmetic();
  if first != 0 {
    return first;
  }
  let second = runtime_u8_shifts_powers_and_queries();
  if second != 0 {
    return second;
  }
  let third = runtime_signed_i8();
  if third != 0 {
    return third;
  }
  let fourth = runtime_other_widths();
  if fourth != 0 {
    return fourth;
  }
  let fifth = const_results();
  if fifth != 0 {
    return fifth;
  }
  let sixth = runtime_next_multiple_rounding();
  if sixth != 0 {
    return sixth;
  }
  42
}
