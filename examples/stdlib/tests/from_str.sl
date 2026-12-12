// `FromStr` and `str::parse` cover every scalar type the library ships, the
// bounds of each integer range, the decimal forms a float accepts, the special
// float words, and the error a rejection carries. The last tests show a user
// type opting in through the trait.

use core::from_str::FromStr;
use core::from_str::ParseError;
use core::from_str::ParseErrorKind;
use core::result::Result;
use std::from_str::FromStr as StdFromStr;
use std::from_str::ParseError as StdParseError;

test func integers_accept_a_sign_and_their_own_range() {
  assert("0".parse::<i32>().unwrap() == 0);
  assert("-0".parse::<i32>().unwrap() == 0);
  assert("+7".parse::<i32>().unwrap() == 7);
  assert("-7".parse::<i32>().unwrap() == -7);
  assert("2147483647".parse::<i32>().unwrap() == 2_147_483_647);
  let minimum = -2_147_483_647 - 1;
  assert("-2147483648".parse::<i32>().unwrap() == minimum);
  assert("127".parse::<i8>().unwrap() == 127);
  assert("-128".parse::<i8>().unwrap() == -128);
  assert("255".parse::<u8>().unwrap() == 255);
  assert("65535".parse::<u16>().unwrap() == 65535);
  assert("4294967295".parse::<u32>().unwrap() == 4294967295);
  assert("18446744073709551615".parse::<u64>().unwrap() == 18446744073709551615);
  assert("9223372036854775807".parse::<i64>().unwrap() == 9223372036854775807);
  assert("-9223372036854775808".parse::<i64>().unwrap() == -9_223_372_036_854_775_807 - 1);
  assert("18446744073709551615".parse::<usize>().unwrap() == 18446744073709551615);
  assert("18446744073709551615".parse::<u128>().unwrap() == 18446744073709551615u128);
  assert(
    "340282366920938463463374607431768211455"
      .parse::<u128>()
      .unwrap() == 340_282_366_920_938_463_463_374_607_431_768_211_455u128
  );
}

test func integers_reject_an_out_of_range_value() {
  assert("128".parse::<i8>().is_err());
  assert("256".parse::<u8>().is_err());
  assert("2147483648".parse::<i32>().is_err());
  assert("-2147483649".parse::<i32>().is_err());
  assert("340282366920938463463374607431768211456".parse::<u128>().is_err());
  let error = "99999999999999999999999999".parse::<i64>().unwrap_err();
  assert(error.kind() == ParseErrorKind::Overflow);
}

test func integers_reject_a_bad_character() {
  let empty = "".parse::<i32>().unwrap_err();
  assert(empty.kind() == ParseErrorKind::Empty);
  assert(empty.index() == 0);

  let sign = "-".parse::<i32>().unwrap_err();
  assert(sign.kind() == ParseErrorKind::InvalidDigit);
  assert(sign.index() == 1);

  let trailing = "42x".parse::<i32>().unwrap_err();
  assert(trailing.kind() == ParseErrorKind::InvalidDigit);
  assert(trailing.index() == 2);

  let space = " 42".parse::<i32>().unwrap_err();
  assert(space.index() == 0);

  let unsigned_signed = "-1".parse::<u32>().unwrap_err();
  assert(unsigned_signed.kind() == ParseErrorKind::InvalidDigit);
  assert(unsigned_signed.index() == 0);

  let underscore = "1_000".parse::<i32>().unwrap_err();
  assert(underscore.index() == 1);
}

test func decimals_accept_the_documented_forms() {
  assert("1.5".parse::<f64>().unwrap() == 1.5);
  assert("-1.5".parse::<f64>().unwrap() == -1.5);
  assert("+2.25".parse::<f64>().unwrap() == 2.25);
  assert("3".parse::<f64>().unwrap() == 3.0);
  assert("5.".parse::<f64>().unwrap() == 5.0);
  assert(".5".parse::<f64>().unwrap() == 0.5);
  assert("0.125".parse::<f64>().unwrap() == 0.125);
  assert("1e3".parse::<f64>().unwrap() == 1000.0);
  assert("1E3".parse::<f64>().unwrap() == 1000.0);
  assert("1e-3".parse::<f64>().unwrap() == 0.001);
  assert("1.5e2".parse::<f64>().unwrap() == 150.0);
  assert("0.5".parse::<f32>().unwrap() == 0.5f32);
  assert("-0.0".parse::<f64>().unwrap() == 0.0);
}

test func decimals_accept_the_special_words() {
  assert("inf".parse::<f64>().unwrap() > 1.0e300);
  assert("-inf".parse::<f64>().unwrap() < -1.0e300);
  assert("Infinity".parse::<f64>().unwrap() > 1.0e300);
  let nan = "nan".parse::<f64>().unwrap();
  assert(nan != nan);
  let negative_nan = "-NaN".parse::<f64>().unwrap();
  assert(negative_nan != negative_nan);
}

test func decimals_reject_a_bad_character() {
  let empty = "".parse::<f64>().unwrap_err();
  assert(empty.kind() == ParseErrorKind::Empty);

  assert("1.2.3".parse::<f64>().is_err());
  assert("1e".parse::<f64>().is_err());
  assert("1e+".parse::<f64>().is_err());
  assert(".".parse::<f64>().is_err());
  assert("-".parse::<f64>().is_err());
  assert("1,5".parse::<f64>().is_err());
  let center = "1..5".parse::<f64>().unwrap_err();
  assert(center.index() == 2);
}

test func scalars_parse_exactly() {
  assert("true".parse::<bool>().unwrap());
  assert(!"false".parse::<bool>().unwrap());
  assert("True".parse::<bool>().is_err());
  assert("".parse::<bool>().unwrap_err().kind() == ParseErrorKind::Empty);

  assert("a".parse::<char>().unwrap() == 'a');
  assert("é".parse::<char>().unwrap() == 'é');
  let two = "ab".parse::<char>().unwrap_err();
  assert(two.kind() == ParseErrorKind::InvalidDigit);
  assert(two.index() == 1);
  assert("".parse::<char>().unwrap_err().kind() == ParseErrorKind::Empty);
}

struct Port {
  number: u16,
}

impl FromStr for Port {
  func from_str(text: *str) -> Result<Port, ParseError> {
    match text.parse::<u16>() {
      Result::Ok(number) => Result::Ok(Port { number: number }),
      Result::Err(error) => Result::Err(error),
    }
  }
}

test func a_user_type_opts_in_through_the_trait() {
  let port = "8080".parse::<Port>().unwrap();
  assert(port.number == 8080);
  assert("70000".parse::<Port>().unwrap_err().kind() == ParseErrorKind::Overflow);
  let explicit = Port::from_str("443").unwrap();
  assert(explicit.number == 443);
}

func read_std<T: StdFromStr>(text: *str) -> Result<T, StdParseError> {
  T::from_str(text)
}

test func the_std_path_names_the_same_contract() {
  assert(read_std::<i32>("7").unwrap() == 7);
}

test func the_trait_works_in_generic_code() {
  assert(read::<i32>("12") == 12);
  assert(read::<f64>("1.5") == 1.5);
  let port = read::<Port>("53");
  assert(port.number == 53);
}

func read<T: FromStr>(text: *str) -> T {
  text.parse::<T>().unwrap()
}
