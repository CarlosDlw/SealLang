// Runtime and compile-time coverage for radix parsing of integers from strings
// and byte slices.

use core::from_str::ParseErrorKind;

const PARSED_U8: u8 = match u8::from_str_radix("ff", 16u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0u8,
};
const PARSED_I8: i8 = match i8::from_str_radix("-128", 10u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0i8,
};
const PARSED_U32: u32 = match u32::from_str_radix("zz", 36u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0u32,
};
const PARSED_BYTES_U64: u64 = match u64::from_ascii(&[49u8, 50u8, 51u8][..]) {
  Result::Ok(value) => value,
  Result::Err(_) => 0u64,
};
const PARSED_HEX_BYTES_I64: i64 = match i64::from_ascii_radix(&[45u8, 55u8, 102u8][..], 16u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0i64,
};
const PARSED_I16_MIN: i16 = match i16::from_str_radix("-32768", 10u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0i16,
};
const PARSED_U16_MAX: u16 = match u16::from_str_radix("ffff", 16u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0u16,
};
const PARSED_I32_MIN: i32 = match i32::from_str_radix("-2147483648", 10u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0i32,
};
const PARSED_I64_MIN: i64 = match i64::from_str_radix("-9223372036854775808", 10u32) {
  Result::Ok(value) => value,
  Result::Err(_) => 0i64,
};
const PARSED_U128_MAX: u128 =
  match u128::from_str_radix("340282366920938463463374607431768211455", 10u32) {
    Result::Ok(value) => value,
    Result::Err(_) => 0u128,
  };
const PARSED_I128_MIN: i128 =
  match i128::from_str_radix("-170141183460469231731687303715884105728", 10u32) {
    Result::Ok(value) => value,
    Result::Err(_) => 0i128,
  };
const EMPTY_IS_AN_ERROR: bool = match u8::from_str_radix("", 10u32) {
  Result::Err(_) => true,
  Result::Ok(_) => false,
};
const BYTE_ERROR_IS_AN_ERROR: bool = match u16::from_ascii(&[0u8; 0][..]) {
  Result::Err(_) => true,
  Result::Ok(_) => false,
};

func ok_u8(text: *str, radix: u32) -> Option<u8> {
  match u8::from_str_radix(text, radix) {
    Result::Ok(value) => Option::Some(value),
    Result::Err(_) => Option::None,
  }
}

func ok_i8(text: *str, radix: u32) -> Option<i8> {
  match i8::from_str_radix(text, radix) {
    Result::Ok(value) => Option::Some(value),
    Result::Err(_) => Option::None,
  }
}

func error_u8(text: *str, radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match u8::from_str_radix(text, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func error_i8(text: *str, radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match i8::from_str_radix(text, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func error_u16(text: *str, radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match u16::from_str_radix(text, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func error_i16(text: *str, radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match i16::from_str_radix(text, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func error_bytes_u8(bytes: *[u8], radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match u8::from_ascii_radix(bytes, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func error_bytes_i8(bytes: *[u8], radix: u32, kind: ParseErrorKind, index: usize) -> bool {
  match i8::from_ascii_radix(bytes, radix) {
    Result::Err(error) => error.kind() == kind && error.index() == index,
    Result::Ok(_) => false,
  }
}

func runtime_radices_and_digits() -> i32 {
  let mut radix = 2u32;
  while radix <= 36u32 {
    let ten = match u32::from_str_radix("10", radix) {
      Result::Ok(value) => value,
      Result::Err(_) => { return 1; }
    };
    if ten != radix {
      return 1;
    }
    let one = match u32::from_str_radix("+1", radix) {
      Result::Ok(value) => value,
      Result::Err(_) => { return 2; }
    };
    if one != 1u32 {
      return 2;
    }
    radix += 1u32;
  }
  if ok_u8("10101010", 2u32) != Option::Some(170u8)
    || ok_u8("377", 8u32) != Option::Some(255u8)
    || ok_u8("42", 10u32) != Option::Some(42u8)
    || ok_u8("ff", 16u32) != Option::Some(255u8)
    || ok_u8("FF", 16u32) != Option::Some(255u8)
    || ok_u8("+ff", 16u32) != Option::Some(255u8)
    || ok_u8("00000042", 10u32) != Option::Some(42u8)
    || ok_u8("0", 10u32) != Option::Some(0u8)
  {
    return 3;
  }
  if ok_i8("-1", 10u32) != Option::Some(-1i8)
    || ok_i8("-80", 16u32) != Option::Some(i8::MIN)
    || ok_i8("+7f", 16u32) != Option::Some(127i8)
    || ok_i8("-0", 10u32) != Option::Some(0i8)
    || ok_i8("z", 36u32) != Option::Some(35i8)
    || ok_i8("-z", 36u32) != Option::Some(-35i8)
  {
    return 4;
  }
  if u32::from_str_radix("z", 36u32).unwrap_or(0u32) != 35u32 {
    return 5;
  }
  return 0;
}

func runtime_errors() -> i32 {
  if !error_u8("", 10u32, ParseErrorKind::Empty, 0)
    || !error_u8("+", 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_u8("-", 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_u8("-1", 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_i8("-", 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_i8("-1-", 10u32, ParseErrorKind::InvalidDigit, 2)
    || !error_u8(" 42", 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_u8("42 ", 10u32, ParseErrorKind::InvalidDigit, 2)
    || !error_u8("4 2", 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_u8("1_000", 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_u8("42x", 10u32, ParseErrorKind::InvalidDigit, 2)
    || !error_u8("2", 2u32, ParseErrorKind::InvalidDigit, 0)
    || !error_u8("g", 16u32, ParseErrorKind::InvalidDigit, 0)
    || !error_u8("1g", 16u32, ParseErrorKind::InvalidDigit, 1)
    || !error_u8("0x10", 16u32, ParseErrorKind::InvalidDigit, 1)
    || !error_u8("é", 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_i8("-é", 10u32, ParseErrorKind::InvalidDigit, 1)
  {
    return 6;
  }
  if !error_u8("256", 10u32, ParseErrorKind::Overflow, 2)
    || !error_u8("999", 10u32, ParseErrorKind::Overflow, 2)
    || !error_i8("128", 10u32, ParseErrorKind::Overflow, 2)
    || !error_i8("-129", 10u32, ParseErrorKind::Overflow, 3)
    || !error_u16("65536", 10u32, ParseErrorKind::Overflow, 4)
    || !error_i16("32768", 10u32, ParseErrorKind::Overflow, 4)
    || !error_i16("-32769", 10u32, ParseErrorKind::Overflow, 5)
  {
    return 7;
  }
  return 0;
}

func runtime_boundaries() -> i32 {
  if !match i8::from_str_radix("-128", 10u32) {
    Result::Ok(value) => value == i8::MIN,
    Result::Err(_) => false,
  } {
    return 8;
  }
  if !match i16::from_str_radix("-32768", 10u32) {
    Result::Ok(value) => value == i16::MIN,
    Result::Err(_) => false,
  } {
    return 9;
  }
  if !match i32::from_str_radix("-2147483648", 10u32) {
    Result::Ok(value) => value == i32::MIN,
    Result::Err(_) => false,
  } {
    return 10;
  }
  if !match i64::from_str_radix("-9223372036854775808", 10u32) {
    Result::Ok(value) => value == i64::MIN,
    Result::Err(_) => false,
  } {
    return 11;
  }
  if !match i128::from_str_radix("-170141183460469231731687303715884105728", 10u32) {
    Result::Ok(value) => value == i128::MIN,
    Result::Err(_) => false,
  } {
    return 12;
  }
  if !match u128::from_str_radix("340282366920938463463374607431768211455", 10u32) {
    Result::Ok(value) => value == u128::MAX,
    Result::Err(_) => false,
  } {
    return 13;
  }
  if !match u64::from_str_radix("ffffffffffffffff", 16u32) {
    Result::Ok(value) => value == u64::MAX,
    Result::Err(_) => false,
  } {
    return 14;
  }
  if !match usize::from_str_radix("10", 10u32) {
    Result::Ok(value) => value == 10usize,
    Result::Err(_) => false,
  } {
    return 15;
  }
  if !match isize::from_str_radix("-10", 10u32) {
    Result::Ok(value) => value == -10isize,
    Result::Err(_) => false,
  } {
    return 16;
  }
  return 0;
}

func runtime_byte_slices() -> i32 {
  if !match u8::from_ascii(&[49u8, 50u8, 51u8][..]) {
    Result::Ok(value) => value == 123u8,
    Result::Err(_) => false,
  } {
    return 17;
  }
  if !match i8::from_ascii(&[45u8, 52u8, 50u8][..]) {
    Result::Ok(value) => value == -42i8,
    Result::Err(_) => false,
  } {
    return 18;
  }
  if !match u8::from_ascii(&[43u8, 52u8, 50u8][..]) {
    Result::Ok(value) => value == 42u8,
    Result::Err(_) => false,
  } {
    return 19;
  }
  if !match u8::from_ascii_radix(&[102u8, 70u8][..], 16u32) {
    Result::Ok(value) => value == 255u8,
    Result::Err(_) => false,
  } {
    return 20;
  }
  if !match u16::from_ascii_radix(&[122u8, 90u8][..], 36u32) {
    Result::Ok(value) => value == 1295u16,
    Result::Err(_) => false,
  } {
    return 21;
  }
  if !match i16::from_ascii_radix(&[45u8, 102u8, 102u8][..], 16u32) {
    Result::Ok(value) => value == -255i16,
    Result::Err(_) => false,
  } {
    return 22;
  }
  if !error_bytes_u8(&[0u8; 0][..], 10u32, ParseErrorKind::Empty, 0)
    || !error_bytes_u8(&[32u8, 52u8][..], 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_bytes_u8(&[52u8, 95u8, 48u8][..], 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_bytes_u8(&[45u8, 49u8][..], 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_bytes_i8(&[45u8, 49u8, 120u8][..], 10u32, ParseErrorKind::InvalidDigit, 2)
    || !error_bytes_u8(&[50u8, 53u8, 56u8][..], 10u32, ParseErrorKind::Overflow, 2)
    || !error_bytes_u8(&[0x80u8][..], 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_bytes_u8(&[49u8, 0xffu8][..], 10u32, ParseErrorKind::InvalidDigit, 1)
    || !error_bytes_u8(&[226u8, 130u8, 172u8][..], 10u32, ParseErrorKind::InvalidDigit, 0)
    || !error_bytes_u8(&[103u8][..], 16u32, ParseErrorKind::InvalidDigit, 0)
    || !error_bytes_u8(&[49u8, 103u8][..], 16u32, ParseErrorKind::InvalidDigit, 1)
  {
    return 23;
  }
  return 0;
}

func const_results() -> i32 {
  if PARSED_U8 != 255u8 || PARSED_I8 != i8::MIN {
    return 30;
  }
  if PARSED_U32 != 1295u32 || PARSED_BYTES_U64 != 123u64 {
    return 31;
  }
  if PARSED_HEX_BYTES_I64 != -127i64 || PARSED_I16_MIN != i16::MIN {
    return 32;
  }
  if PARSED_U16_MAX != u16::MAX || PARSED_I32_MIN != i32::MIN {
    return 33;
  }
  if PARSED_I64_MIN != i64::MIN || PARSED_U128_MAX != u128::MAX {
    return 34;
  }
  if PARSED_I128_MIN != i128::MIN || !EMPTY_IS_AN_ERROR || !BYTE_ERROR_IS_AN_ERROR {
    return 35;
  }
  return 0;
}

func main() -> i32 {
  let first = runtime_radices_and_digits();
  if first != 0 {
    return first;
  }
  let second = runtime_errors();
  if second != 0 {
    return second;
  }
  let third = runtime_boundaries();
  if third != 0 {
    return third;
  }
  let fourth = runtime_byte_slices();
  if fourth != 0 {
    return fourth;
  }
  let fifth = const_results();
  if fifth != 0 {
    return fifth;
  }
  42
}
