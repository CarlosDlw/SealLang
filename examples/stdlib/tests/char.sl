func option_char_is(value: Option<char>, expected: char) -> bool {
  match value {
    Option::Some(actual) => actual == expected,
    Option::None => false,
  }
}

func option_char_is_none(value: Option<char>) -> bool {
  match value {
    Option::Some(_) => false,
    Option::None => true,
  }
}

func option_u32_is(value: Option<u32>, expected: u32) -> bool {
  match value {
    Option::Some(actual) => actual == expected,
    Option::None => false,
  }
}

func option_u32_is_none(value: Option<u32>) -> bool {
  match value {
    Option::Some(_) => false,
    Option::None => true,
  }
}

test func char_ascii_methods_cover_their_ranges() {
  assert('a'.is_ascii());
  assert('Z'.is_ascii());
  assert('0'.is_ascii());
  assert(' '.is_ascii());
  assert('\u{7f}'.is_ascii());
  assert(!'\u{80}'.is_ascii());
  assert(!'é'.is_ascii());
  assert(!'🦀'.is_ascii());

  assert('0'.is_ascii_digit());
  assert('9'.is_ascii_digit());
  assert(!'/'.is_ascii_digit());
  assert(!':'.is_ascii_digit());
  assert(!'٠'.is_ascii_digit());

  assert('A'.is_ascii_alphabetic());
  assert('z'.is_ascii_alphabetic());
  assert(!'@'.is_ascii_alphabetic());
  assert(!'['.is_ascii_alphabetic());
  assert(!'é'.is_ascii_alphabetic());

  assert('0'.is_ascii_hexdigit());
  assert('9'.is_ascii_hexdigit());
  assert('a'.is_ascii_hexdigit());
  assert('F'.is_ascii_hexdigit());
  assert(!'g'.is_ascii_hexdigit());
  assert(!'G'.is_ascii_hexdigit());
  assert(!':'.is_ascii_hexdigit());

  assert('0'.is_ascii_octdigit());
  assert('7'.is_ascii_octdigit());
  assert(!'8'.is_ascii_octdigit());
  assert(!'/'.is_ascii_octdigit());

  assert('0'.is_ascii_alphanumeric());
  assert('a'.is_ascii_alphanumeric());
  assert('Z'.is_ascii_alphanumeric());
  assert(!'_'.is_ascii_alphanumeric());
  assert(!'-'.is_ascii_alphanumeric());
  assert(!'é'.is_ascii_alphanumeric());
}

test func char_whitespace_and_control_methods_match_unicode() {
  assert(' '.is_whitespace());
  assert(' '.is_ascii_whitespace());
  assert('\t'.is_whitespace());
  assert('\n'.is_whitespace());
  assert('\r'.is_whitespace());
  assert('\u{b}'.is_ascii_whitespace());
  assert('\u{c}'.is_ascii_whitespace());
  assert('\u{85}'.is_whitespace());
  assert(!'\u{85}'.is_ascii_whitespace());
  assert('\u{a0}'.is_whitespace());
  assert('\u{1680}'.is_whitespace());
  assert('\u{2000}'.is_whitespace());
  assert('\u{200a}'.is_whitespace());
  assert('\u{2028}'.is_whitespace());
  assert('\u{2029}'.is_whitespace());
  assert('\u{202f}'.is_whitespace());
  assert('\u{205f}'.is_whitespace());
  assert('\u{3000}'.is_whitespace());
  assert(!'a'.is_whitespace());
  assert(!'\0'.is_whitespace());
  assert(!'\u{200b}'.is_whitespace());
  assert(!'é'.is_whitespace());

  assert('\0'.is_control());
  assert('\0'.is_ascii_control());
  assert('\u{1f}'.is_control());
  assert('\u{1f}'.is_ascii_control());
  assert('\u{7f}'.is_control());
  assert('\u{7f}'.is_ascii_control());
  assert('\u{80}'.is_control());
  assert(!'\u{80}'.is_ascii_control());
  assert('\u{9f}'.is_control());
  assert(!'\u{9f}'.is_ascii_control());
  assert(!' '.is_control());
  assert(!'\u{a0}'.is_control());
  assert(!'a'.is_control());
}

test func char_digit_conversion_validates_radix_and_value() {
  assert(option_u32_is('0'.to_digit(10u32), 0u32));
  assert(option_u32_is('9'.to_digit(10u32), 9u32));
  assert(option_u32_is('A'.to_digit(11u32), 10u32));
  assert(option_u32_is('a'.to_digit(16u32), 10u32));
  assert(option_u32_is('Z'.to_digit(36u32), 35u32));
  assert(option_u32_is('z'.to_digit(36u32), 35u32));
  assert(option_u32_is('1'.to_digit(2u32), 1u32));
  assert(option_u32_is_none('2'.to_digit(2u32)));
  assert(option_u32_is_none('z'.to_digit(35u32)));
  assert(option_u32_is_none('a'.to_digit(10u32)));
  assert(option_u32_is_none('0'.to_digit(0u32)));
  assert(option_u32_is_none('0'.to_digit(1u32)));
  assert(option_u32_is_none('0'.to_digit(37u32)));
  assert(option_u32_is_none('g'.to_digit(16u32)));
  assert(option_u32_is_none(':'.to_digit(10u32)));
  assert(option_u32_is_none('+'.to_digit(10u32)));
  assert(option_u32_is_none('é'.to_digit(10u32)));
  assert(option_u32_is_none('\0'.to_digit(10u32)));

  assert(option_char_is(char::from_digit(0u32, 2u32), '0'));
  assert(option_char_is(char::from_digit(1u32, 2u32), '1'));
  assert(option_char_is(char::from_digit(10u32, 16u32), 'a'));
  assert(option_char_is(char::from_digit(35u32, 36u32), 'z'));
  assert(option_char_is_none(char::from_digit(2u32, 2u32)));
  assert(option_char_is_none(char::from_digit(36u32, 36u32)));
  assert(option_char_is_none(char::from_digit(0u32, 0u32)));
  assert(option_char_is_none(char::from_digit(0u32, 1u32)));
  assert(option_char_is_none(char::from_digit(0u32, 37u32)));
  assert(option_char_is_none(char::from_digit(1000u32, 36u32)));
}

test func char_digit_conversion_round_trips_every_base() {
  let mut radix: u32 = 2;
  while radix <= 36 {
    let mut value: u32 = 0;
    while value < radix {
      match char::from_digit(value, radix) {
        Option::Some(digit) => {
          assert(option_u32_is(digit.to_digit(radix), value));
        }
        Option::None => panic("expected a digit character"),
      }
      value += 1;
    }
    assert(option_char_is_none(char::from_digit(radix, radix)));
    radix += 1;
  }
}
