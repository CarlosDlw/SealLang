func main() -> i32 {
  let mut index = 0u16;
  while index < 256u16 {
    let byte = index as u8;
    if byte.count_zeros() + byte.count_ones() != 8u32 {
      return 1;
    }
    if byte.leading_ones() != (255u8 - byte).leading_zeros() {
      return 2;
    }
    if byte.trailing_ones() != (255u8 - byte).trailing_zeros() {
      return 3;
    }
    let width = byte.bit_width();
    if byte == 0u8 {
      if width != 0u32 {
        return 4;
      }
    } else if width + byte.leading_zeros() != 8u32 {
      return 4;
    }
    let highest = byte.isolate_highest_one();
    if byte == 0u8 {
      if highest != 0u8 {
        return 5;
      }
    } else {
      if !highest.is_power_of_two() || highest.bit_width() != width || (highest & byte) != highest {
        return 5;
      }
    }
    let lowest = byte.isolate_lowest_one();
    if byte == 0u8 {
      if lowest != 0u8 {
        return 6;
      }
    } else if !lowest.is_power_of_two() || (lowest & byte) != lowest || lowest.trailing_zeros() != byte.trailing_zeros() {
      return 6;
    }
    if byte.reverse_bits().reverse_bits() != byte {
      return 7;
    }
    if byte.is_power_of_two() != (byte != 0u8 && (byte & (byte - 1u8)) == 0u8) {
      return 8;
    }
    let root = byte.isqrt();
    let widened_root = root as u16;
    let widened_byte = byte as u16;
    if widened_root * widened_root > widened_byte {
      return 9;
    }
    let next_root = widened_root + 1u16;
    if next_root * next_root <= widened_byte {
      return 9;
    }
    let next_power = byte.next_power_of_two();
    if byte <= 128u8 {
      if !next_power.is_power_of_two() || next_power < byte {
        return 10;
      }
      if byte > 1u8 && (next_power / 2u8) >= byte {
        return 10;
      }
    } else if next_power != 0u8 {
      return 10;
    }
    let upper = byte.to_ascii_uppercase();
    if byte >= 97u8 && byte <= 122u8 {
      if upper != byte - 32u8 {
        return 11;
      }
    } else if upper != byte {
      return 11;
    }
    let lower = byte.to_ascii_lowercase();
    if byte >= 65u8 && byte <= 90u8 {
      if lower != byte + 32u8 {
        return 12;
      }
    } else if lower != byte {
      return 12;
    }
    if !byte.eq_ignore_ascii_case(byte) || !byte.eq_ignore_ascii_case(lower) || !byte.eq_ignore_ascii_case(upper) {
      return 13;
    }
    let alpha = (byte >= 65u8 && byte <= 90u8) || (byte >= 97u8 && byte <= 122u8);
    let digit = byte >= 48u8 && byte <= 57u8;
    let upper_hex = byte >= 65u8 && byte <= 70u8;
    let lower_hex = byte >= 97u8 && byte <= 102u8;
    let punct = (byte >= 33u8 && byte <= 47u8) || (byte >= 58u8 && byte <= 64u8) || (byte >= 91u8 && byte <= 96u8) || (byte >= 123u8 && byte <= 126u8);
    let space = byte == 32u8 || byte == 9u8 || byte == 10u8 || byte == 11u8 || byte == 12u8 || byte == 13u8;
    if byte.is_ascii() != (byte <= 127u8) {
      return 14;
    }
    if byte.is_ascii_alphabetic() != alpha || byte.is_ascii_lowercase() != (byte >= 97u8 && byte <= 122u8) {
      return 15;
    }
    if byte.is_ascii_alphanumeric() != (alpha || digit) || byte.is_ascii_digit() != digit {
      return 16;
    }
    if byte.is_ascii_hexdigit() != (digit || upper_hex || lower_hex) || byte.is_ascii_punctuation() != punct {
      return 17;
    }
    if byte.is_ascii_graphic() != (byte >= 33u8 && byte <= 126u8) || byte.is_ascii_whitespace() != space {
      return 18;
    }
    if byte.is_ascii_control() != (byte <= 31u8 || byte == 127u8) {
      return 19;
    }
    if byte != 0u8 {
      let log2 = byte.ilog2();
      if log2 > 7u32 || 2u8.pow(log2) > byte {
        return 20;
      }
      if log2 < 7u32 && 2u8.pow(log2 + 1u32) <= byte {
        return 20;
      }
    }
    let mul = byte.carrying_mul(3u8, 5u8);
    let wide_mul = (byte as u16) * 3u16 + 5u16;
    if mul.0 != (wide_mul as u8) || mul.1 != (wide_mul / 256u16) as u8 {
      return 21;
    }
    let mul_add = byte.carrying_mul_add(3u8, 5u8, 9u8);
    let wide_mul_add = wide_mul + 9u16;
    if mul_add.0 != (wide_mul_add as u8) || mul_add.1 != (wide_mul_add / 256u16) as u8 {
      return 22;
    }
    let carry = byte.carrying_add(200u8, true);
    let wide_add = (byte as u16) + 200u16 + 1u16;
    if carry.0 != (wide_add as u8) || carry.1 != (wide_add > 255u16) {
      return 23;
    }
    let borrow = byte.borrowing_sub(200u8, true);
    if borrow.1 != ((byte as u16) < 201u16) {
      return 24;
    }
    let product = byte.carrying_mul(255u8, 255u8);
    let wide_product = (byte as u16) * 255u16 + 255u16;
    if product.0 != (wide_product as u8) || product.1 != (wide_product / 256u16) as u8 {
      return 25;
    }
    index = index + 1u16;
  }
  42
}
