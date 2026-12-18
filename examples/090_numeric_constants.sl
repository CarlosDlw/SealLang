// Every integer and floating-point primitive exposes inherent associated
// constants: `MIN`, `MAX`, and `BITS`. The pointer-sized types select their
// values from the target width, and the `min_value`/`max_value` functions are
// legacy aliases for `MIN` and `MAX`. The documented result is 42.

const FIXED_OK: bool =
  i8::MIN == -128i8 && i8::MAX == 127i8 && i8::BITS == 8u32 &&
  i16::MIN == -32768i16 && i16::MAX == 32767i16 && i16::BITS == 16u32 &&
  i32::MIN == -2147483648i32 && i32::MAX == 2147483647i32 && i32::BITS == 32u32 &&
  i64::MIN == -9223372036854775808i64 && i64::MAX == 9223372036854775807i64 && i64::BITS == 64u32 &&
  i128::MIN == -170141183460469231731687303715884105728i128 &&
  i128::MAX == 170141183460469231731687303715884105727i128 && i128::BITS == 128u32 &&
  u8::MIN == 0u8 && u8::MAX == 255u8 && u8::BITS == 8u32 &&
  u16::MIN == 0u16 && u16::MAX == 65535u16 && u16::BITS == 16u32 &&
  u32::MIN == 0u32 && u32::MAX == 4294967295u32 && u32::BITS == 32u32 &&
  u64::MIN == 0u64 && u64::MAX == 18446744073709551615u64 && u64::BITS == 64u32 &&
  u128::MIN == 0u128 && u128::MAX == 340282366920938463463374607431768211455u128 &&
  u128::BITS == 128u32;

const POINTER_WIDTH_OK: bool =
  usize::MIN == 0usize && usize::BITS == 64u32 && usize::MAX == 18446744073709551615usize &&
  isize::MIN == -9223372036854775808isize && isize::MAX == 9223372036854775807isize &&
  isize::BITS == 64u32;

const FLOAT_OK: bool =
  f32::MIN.to_bits() == 4286578687u32 && f32::MAX.to_bits() == 2139095039u32 && f32::BITS == 32u32 &&
  f64::MIN.to_bits() == 18442240474082181119u64 && f64::MAX.to_bits() == 9218868437227405311u64 &&
  f64::BITS == 64u32;

const ALIASES_OK: bool =
  i8::min_value() == i8::MIN && i8::max_value() == i8::MAX &&
  i128::min_value() == i128::MIN && u128::max_value() == u128::MAX &&
  usize::min_value() == usize::MIN && isize::max_value() == isize::MAX &&
  c_int::MAX == 2147483647i32 && c_int::MIN == -2147483648i32 &&
  size_t::BITS == usize::BITS && size_t::MAX == usize::MAX &&
  c_char::BITS == 8u32 &&
  ((c_char::MIN as i64) == (i8::MIN as i64) || (c_char::MIN as i64) == (u8::MIN as i64));

// An associated constant works in a constant generic argument and an array
// length, because it is evaluated in the same constant context as any other
// `const`.
struct Width<const N: u32> {
  marker: (),
}

const FN_MARKER: Width<{ u8::BITS }> = Width { marker: () };
const BYTE_ROW: [u8; { u8::BITS as usize }] = [0; 8];

func main() -> i32 {
  let marker = FN_MARKER.marker;
  let _ = marker;
  if FIXED_OK
    && POINTER_WIDTH_OK
    && FLOAT_OK
    && ALIASES_OK
    && BYTE_ROW.len() == 8usize
  {
    42
  } else {
    0
  }
}
