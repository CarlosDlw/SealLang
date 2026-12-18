// Numeric intrinsic methods that return tuples, byte arrays, signed values,
// widened values, and characters, at compile time and at run time.

const OVER_U8: (u8, bool) = 255u8.overflowing_add(1u8);
const OVER_I8: (i8, bool) = 127i8.overflowing_add(1i8);
const BE_U32: [u8; 4] = 0x01020304u32.to_be_bytes();
const FROM_U32: u32 = 0u32.from_be_bytes([1u8, 2u8, 3u8, 4u8]);
const CAST_I8: i8 = 200u8.cast_signed();
const UPPER: bool = 65u8.is_ascii_uppercase();
const WIDE: u16 = 200u8.widening_mul(200u8);
const UNSAFE_CHAR: char = unsafe { 65u8.as_ascii_unchecked() };

func main() -> i32 {
  if OVER_U8.0 != 0u8 || !OVER_U8.1 {
    return 1;
  }
  if OVER_I8.0 != -128i8 || !OVER_I8.1 {
    return 2;
  }
  if BE_U32[0] != 1u8 || BE_U32[3] != 4u8 {
    return 3;
  }
  if FROM_U32 != 0x01020304u32 {
    return 4;
  }
  if CAST_I8 != -56i8 {
    return 5;
  }
  if !UPPER {
    return 6;
  }
  if WIDE != 40000u16 {
    return 7;
  }
  if UNSAFE_CHAR != 'A' {
    return 8;
  }
  let mut raw = 97u8;
  raw.make_ascii_uppercase();
  if raw != 65u8 {
    return 9;
  }
  if 64u8.is_ascii_uppercase() || !90u8.is_ascii_uppercase() {
    return 10;
  }
  let pair = 255u8.overflowing_add(2u8);
  let wrapped = pair.0;
  let overflow = pair.1;
  if wrapped != 1u8 || !overflow {
    return 11;
  }
  let bytes = 258u16.to_be_bytes();
  if bytes[0] != 1u8 || bytes[1] != 2u8 {
    return 12;
  }
  if 0u16.from_be_bytes([1u8, 2u8]) != 258u16 {
    return 13;
  }
  if 255u8.cast_signed() != -1i8 {
    return 14;
  }
  let ascii = unsafe { 90u8.as_ascii_unchecked() };
  if ascii != 'Z' {
    return 15;
  }
  if 100u8.widening_mul(3u8) != 300u16 {
    return 16;
  }
  42
}
