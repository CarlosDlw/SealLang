module char;

use option::Option;

/// The lowercase digit characters for the bases up to 36.
const DIGIT_CHARS: [char; 36] = [
  '0',
  '1',
  '2',
  '3',
  '4',
  '5',
  '6',
  '7',
  '8',
  '9',
  'a',
  'b',
  'c',
  'd',
  'e',
  'f',
  'g',
  'h',
  'i',
  'j',
  'k',
  'l',
  'm',
  'n',
  'o',
  'p',
  'q',
  'r',
  's',
  't',
  'u',
  'v',
  'w',
  'x',
  'y',
  'z',
];

impl char {
  /// Reports whether the scalar has the Unicode `White_Space` property.
  public func is_whitespace(self: char) -> bool {
    let code = self.to_u32();
    (code >= 0x9 && code <= 0xd)
      || code == 0x20
      || code == 0x85
      || code == 0xa0
      || code == 0x1680
      || (code >= 0x2000 && code <= 0x200a)
      || code == 0x2028
      || code == 0x2029
      || code == 0x202f
      || code == 0x205f
      || code == 0x3000
  }

  /// Reports whether the scalar is an ASCII hexadecimal digit.
  public func is_ascii_hexdigit(self: char) -> bool {
    let code = self.to_u32();
    (code >= 48 && code <= 57)
      || (code >= 65 && code <= 70)
      || (code >= 97 && code <= 102)
  }

  /// Reports whether the scalar is an ASCII octal digit.
  public func is_ascii_octdigit(self: char) -> bool {
    let code = self.to_u32();
    code >= 48 && code <= 55
  }

  /// Reports whether the scalar is an ASCII letter or digit.
  public func is_ascii_alphanumeric(self: char) -> bool {
    let code = self.to_u32();
    (code >= 48 && code <= 57)
      || (code >= 65 && code <= 90)
      || (code >= 97 && code <= 122)
  }

  /// Reports whether the scalar is an ASCII control character.
  ///
  /// This covers `U+0000..=U+001F` and `U+007F`.
  public func is_ascii_control(self: char) -> bool {
    let code = self.to_u32();
    code <= 0x1f || code == 0x7f
  }

  /// Reports whether the scalar is a Unicode control character.
  ///
  /// This is the `Cc` general category: `U+0000..=U+001F` and
  /// `U+007F..=U+009F`.
  public func is_control(self: char) -> bool {
    let code = self.to_u32();
    code <= 0x1f || (code >= 0x7f && code <= 0x9f)
  }

  /// Converts the scalar to its numeric value in `radix`.
  ///
  /// Only ASCII digits and letters are accepted. `radix` must be in `2..=36` and
  /// the scalar must name a value below `radix`; any other input returns
  /// `Option::None`.
  public func to_digit(self: char, radix: u32) -> Option<u32> {
    if radix < 2 || radix > 36 {
      return Option::None;
    }
    let code = self.to_u32();
    if code >= 48 && code <= 57 {
      let value = code - 48;
      if value < radix {
        return Option::Some(value);
      }
      return Option::None;
    }
    if code >= 65 && code <= 90 {
      let value = code - 65 + 10;
      if value < radix {
        return Option::Some(value);
      }
      return Option::None;
    }
    if code >= 97 && code <= 122 {
      let value = code - 97 + 10;
      if value < radix {
        return Option::Some(value);
      }
      return Option::None;
    }
    Option::None
  }

  /// Returns the lowercase digit character for `value` in `radix`.
  ///
  /// `radix` must be in `2..=36` and `value` must be below `radix`. Any other
  /// input returns `Option::None`.
  public func from_digit(value: u32, radix: u32) -> Option<char> {
    if radix < 2 || radix > 36 || value >= radix {
      return Option::None;
    }
    Option::Some(DIGIT_CHARS[value as usize])
  }
}
