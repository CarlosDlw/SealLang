// Numeric primitive associated constants are available from `core` with both
// the full standard library and `--core-only`: their values, types, widths,
// legacy aliases, byte-order aliases, and constant-context use are checked
// here.

const BYTE_BITS: u32 = u8::BITS;
const BYTE_ROW: [u8; { u8::BITS as usize }] = [0; 8];

test func integer_bounds_and_widths_match_their_types() {
  assert(i8::MIN == -128i8 && i8::MAX == 127i8 && i8::BITS == 8u32);
  assert(i16::MIN == -32768i16 && i16::MAX == 32767i16 && i16::BITS == 16u32);
  assert(i32::MIN == -2147483648i32 && i32::MAX == 2147483647i32 && i32::BITS == 32u32);
  assert(i64::MIN == -9223372036854775808i64 && i64::MAX == 9223372036854775807i64);
  assert(i128::MIN == -170141183460469231731687303715884105728i128);
  assert(i128::MAX == 170141183460469231731687303715884105727i128);
  assert(i128::BITS == 128u32);

  assert(u8::MIN == 0u8 && u8::MAX == 255u8 && u8::BITS == 8u32);
  assert(u16::MIN == 0u16 && u16::MAX == 65535u16 && u16::BITS == 16u32);
  assert(u32::MIN == 0u32 && u32::MAX == 4294967295u32 && u32::BITS == 32u32);
  assert(u64::MIN == 0u64 && u64::MAX == 18446744073709551615u64);
  assert(u128::MIN == 0u128);
  assert(u128::MAX == 340282366920938463463374607431768211455u128);
  assert(u128::BITS == 128u32);
}

test func pointer_sized_constants_follow_the_target() {
  assert(usize::MIN == 0usize);
  assert(usize::BITS == isize::BITS);
  assert(isize::MAX > 0isize);
  assert(isize::MIN < 0isize);
  if usize::BITS == 64u32 {
    assert(usize::MAX == 18446744073709551615usize);
    assert(isize::MAX == 9223372036854775807isize);
    assert(isize::MIN == -9223372036854775808isize);
  } else {
    assert(usize::BITS == 32u32);
    assert(usize::MAX == 4294967295usize);
    assert(isize::MAX == 2147483647isize);
    assert(isize::MIN == -2147483648isize);
  }
}

test func float_constants_use_exact_ieee_bits() {
  assert(f32::MIN.to_bits() == 4286578687u32);
  assert(f32::MAX.to_bits() == 2139095039u32);
  assert(f32::BITS == 32u32);
  assert(f64::MIN.to_bits() == 18442240474082181119u64);
  assert(f64::MAX.to_bits() == 9218868437227405311u64);
  assert(f64::BITS == 64u32);
}

test func legacy_aliases_return_the_constants() {
  assert(i8::min_value() == i8::MIN && i8::max_value() == i8::MAX);
  assert(i16::min_value() == i16::MIN && i16::max_value() == i16::MAX);
  assert(i32::min_value() == i32::MIN && i32::max_value() == i32::MAX);
  assert(i64::min_value() == i64::MIN && i64::max_value() == i64::MAX);
  assert(i128::min_value() == i128::MIN && i128::max_value() == i128::MAX);
  assert(isize::min_value() == isize::MIN && isize::max_value() == isize::MAX);
  assert(u8::min_value() == u8::MIN && u8::max_value() == u8::MAX);
  assert(u16::min_value() == u16::MIN && u16::max_value() == u16::MAX);
  assert(u32::min_value() == u32::MIN && u32::max_value() == u32::MAX);
  assert(u64::min_value() == u64::MIN && u64::max_value() == u64::MAX);
  assert(u128::min_value() == u128::MIN && u128::max_value() == u128::MAX);
  assert(usize::min_value() == usize::MIN && usize::max_value() == usize::MAX);
}

test func c_alias_constants_match_their_target_types() {
  assert(c_int::MIN == i32::MIN && c_int::MAX == i32::MAX && c_int::BITS == 32u32);
  assert(c_uint::MIN == u32::MIN && c_uint::MAX == u32::MAX && c_uint::BITS == 32u32);
  assert(size_t::MIN == usize::MIN && size_t::MAX == usize::MAX);
  assert(size_t::BITS == usize::BITS);
  assert(c_char::BITS == 8u32);
  let signed = (c_char::MIN as i64) == (i8::MIN as i64);
  let unsigned = (c_char::MIN as i64) == (u8::MIN as i64);
  assert(signed || unsigned);
}

test func constants_work_in_constant_contexts() {
  assert(BYTE_BITS == 8u32);
  assert(BYTE_ROW.len() == 8usize);
  let values: [u8; { u16::BITS as usize }] = [0; 16];
  assert(values.len() == 16usize);
}
