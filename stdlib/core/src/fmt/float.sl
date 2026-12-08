module fmt;

use option::Option;
use result::Result;

const BIG_LIMBS: usize = 40;
// Every finite f64 has at most 1074 fractional decimal digits; 1100 leaves
// room for rounding and for the integer part of a large value.
const MAX_FLOAT_DIGITS: usize = 1100;

/// A fixed-capacity unsigned integer used by the decimal conversion.
///
/// The largest value during conversion is below 2^1200, which fits in the 48
/// limbs. Every operation is bounded and performed on the stack.
struct Big {
  limbs: [u32; 40],
  len: usize,
}

impl Copy for Big {}

impl Big {
  func zero() -> Big {
    Big { limbs: [0u32; 40], len: 1 }
  }

  func from_u64(value: u64) -> Big {
    let mut big = Big::zero();
    big.limbs[0] = value as u32;
    big.limbs[1] = (value >> 32) as u32;
    big.len = if big.limbs[1] == 0 { 1 } else { 2 };
    big
  }

  func normalize(self: *mut Big) {
    while (*self).len > 1 && (*self).limbs[(*self).len - 1] == 0 {
      (*self).len -= 1;
    }
  }

  func compare(self: *Big, other: *Big) -> i32 {
    if (*self).len != (*other).len {
      return if (*self).len > (*other).len { 1 } else { -1 };
    }
    let mut index = (*self).len;
    while index > 0 {
      index -= 1;
      let left = (*self).limbs[index];
      let right = (*other).limbs[index];
      if left != right {
        return if left > right { 1 } else { -1 };
      }
    }
    0
  }

  func shift_left(self: *mut Big, bits: u32) {
    if bits == 0 {
      return;
    }
    let limb_shift = (bits / 32) as usize;
    let bit_shift = bits % 32;
    let mut result = Big::zero();
    let mut index: usize = 0;
    while index < (*self).len && index + limb_shift < BIG_LIMBS {
      let value = ((*self).limbs[index] as u64) << (bit_shift as u64);
      result.limbs[index + limb_shift] =
        result.limbs[index + limb_shift] | (value & 0xffff_ffffu64) as u32;
      if index + limb_shift + 1 < BIG_LIMBS {
        result.limbs[index + limb_shift + 1] =
          result.limbs[index + limb_shift + 1] | (value >> 32) as u32;
      }
      index += 1;
    }
    result.len = (*self).len + limb_shift + 1;
    if result.len > BIG_LIMBS {
      result.len = BIG_LIMBS;
    }
    result.normalize();
    *self = result;
  }

  func multiply_small(self: *mut Big, factor: u32) {
    let mut carry: u64 = 0;
    let mut index: usize = 0;
    while index < (*self).len {
      let product = ((*self).limbs[index] as u64) * (factor as u64) + carry;
      (*self).limbs[index] = (product & 0xffff_ffffu64) as u32;
      carry = product >> 32;
      index += 1;
    }
    if carry != 0 && (*self).len < BIG_LIMBS {
      (*self).limbs[(*self).len] = carry as u32;
      (*self).len += 1;
    }
  }

  func add_assign(self: *mut Big, other: *Big) {
    let length = if (*self).len > (*other).len { (*self).len } else { (*other).len };
    let mut carry: u64 = 0;
    let mut index: usize = 0;
    while index < length {
      let left = if index < (*self).len { (*self).limbs[index] as u64 } else { 0 };
      let right = if index < (*other).len { (*other).limbs[index] as u64 } else { 0 };
      let sum = left + right + carry;
      if index < BIG_LIMBS {
        (*self).limbs[index] = (sum & 0xffff_ffffu64) as u32;
      }
      carry = sum >> 32;
      index += 1;
    }
    if carry != 0 && length < BIG_LIMBS {
      (*self).limbs[length] = carry as u32;
      (*self).len = length + 1;
    } else {
      (*self).len = if length == 0 { 1 } else { length };
    }
    (*self).normalize();
  }

  func subtract_assign(self: *mut Big, other: *Big) {
    let mut borrow: u64 = 0;
    let mut index: usize = 0;
    while index < (*self).len {
      let left = (*self).limbs[index] as u64;
      let right = if index < (*other).len { (*other).limbs[index] as u64 } else { 0 };
      let subtrahend = right + borrow;
      if left >= subtrahend {
        (*self).limbs[index] = (left - subtrahend) as u32;
        borrow = 0;
      } else {
        (*self).limbs[index] = ((1u64 << 32) + left - subtrahend) as u32;
        borrow = 1;
      }
      index += 1;
    }
    (*self).normalize();
  }

  func multiply_decimal(self: *mut Big) {
    self.multiply_small(10);
  }
}

/// A decimal coefficient and the exponent of its first digit.
struct Decimal {
  digits: [u8; 1100],
  len: usize,
  exponent: i32,
  negative: bool,
}

/// What a float presentation asks the decimal writer to produce.
enum FloatMode {
  Fixed,
  Scientific,
}

func push_byte(buffer: *mut [u8], length: *mut usize, byte: u8) {
  if (*length) < buffer.len() {
    buffer[*length] = byte;
    *length += 1;
  }
}

func push_text(buffer: *mut [u8], length: *mut usize, text: *str) {
  let bytes = text.as_bytes();
  let mut index: usize = 0;
  while index < bytes.len() {
    push_byte(buffer, length, bytes[index]);
    index += 1;
  }
}

func push_usize(buffer: *mut [u8], length: *mut usize, value: usize) {
  let mut digits: [u8; 20] = [0u8; 20];
  let mut count: usize = 0;
  let mut current = value;
  if current == 0 {
    push_byte(buffer, length, '0'.to_u32() as u8);
    return;
  }
  while current != 0 && count < 20 {
    digits[19 - count] = (current % 10) as u8 + '0'.to_u32() as u8;
    current /= 10;
    count += 1;
  }
  let mut index: usize = 0;
  while index < count {
    push_byte(buffer, length, digits[20 - count + index]);
    index += 1;
  }
}

func push_zeros(buffer: *mut [u8], length: *mut usize, count: usize) {
  let mut index: usize = 0;
  while index < count {
    push_byte(buffer, length, '0'.to_u32() as u8);
    index += 1;
  }
}

/// The exact binary range around a finite float.
struct BinaryParts {
  r: Big,
  s: Big,
  plus: Big,
  minus: Big,
  negative: bool,
  special: bool,
}

/// Whether a float is an infinity and whether it carries a negative sign.
struct InfinityInfo {
  infinite: bool,
  negative: bool,
}

/// Decomposes the IEEE representation into an exact binary range.
///
/// The returned `r`, `s`, and margins satisfy `value = r / s`; the digits are
/// generated by repeated decimal scaling. `negative` is the raw sign bit so
/// `-0.0` keeps its sign.
func decimal_parts(
  bits: u64,
  fraction_bits: u32,
  exponent_bits: u32,
  bias: i32,
) -> BinaryParts {
  let sign = (bits >> ((fraction_bits + exponent_bits) as u64)) & 1;
  let exponent_mask = (1u64 << (exponent_bits as u64)) - 1u64;
  let exponent = ((bits >> (fraction_bits as u64)) & exponent_mask) as i32;
  let fraction_mask = (1u64 << (fraction_bits as u64)) - 1u64;
  let fraction = bits & fraction_mask;
  let mut mantissa = fraction;
  let mut power_exponent: i32 = 0;
  let mut power_of_two = false;
  let mut special = false;

  if exponent == 0 {
    power_exponent = 1 - bias - (fraction_bits as i32);
  } else if exponent == ((1i32 << (exponent_bits as i32)) - 1) {
    special = true;
  } else {
    mantissa = (1u64 << (fraction_bits as u64)) | fraction;
    power_exponent = exponent - bias - (fraction_bits as i32);
    power_of_two = fraction == 0 && exponent > 1;
  }

  let mut r = Big::from_u64(mantissa);
  r.multiply_small(4);
  let mut s = Big::from_u64(4);
  let mut plus = Big::from_u64(2);
  let mut minus = if power_of_two { Big::from_u64(1) } else { Big::from_u64(2) };

  if power_exponent >= 0 {
    r.shift_left(power_exponent as u32);
    plus.shift_left(power_exponent as u32);
    minus.shift_left(power_exponent as u32);
  } else {
    s.shift_left((-power_exponent) as u32);
  }

  BinaryParts {
    r: r,
    s: s,
    plus: plus,
    minus: minus,
    negative: sign == 1,
    special: special,
  }
}

func decimal_infinity(
  bits: u64,
  fraction_bits: u32,
  exponent_bits: u32,
) -> InfinityInfo {
  let sign = (bits >> ((fraction_bits + exponent_bits) as u64)) & 1;
  let exponent_mask = (1u64 << (exponent_bits as u64)) - 1u64;
  let exponent = ((bits >> (fraction_bits as u64)) & exponent_mask) as i32;
  let fraction = bits & ((1u64 << (fraction_bits as u64)) - 1u64);
  let special = exponent == ((1i32 << (exponent_bits as i32)) - 1);
  InfinityInfo {
    infinite: special && fraction == 0,
    negative: sign == 1,
  }
}

/// Returns whether the representation is either signed zero.
func is_zero(bits: u64, fraction_bits: u32, exponent_bits: u32) -> bool {
  let exponent_mask = (1u64 << (exponent_bits as u64)) - 1u64;
  let exponent = (bits >> (fraction_bits as u64)) & exponent_mask;
  let fraction = bits & ((1u64 << (fraction_bits as u64)) - 1u64);
  exponent == 0 && fraction == 0
}

/// Generates the shortest decimal digits that round-trip, or the requested
/// number of significant digits for a precision.
func decimal_digits(
  bits: u64,
  fraction_bits: u32,
  exponent_bits: u32,
  bias: i32,
  requested: usize,
) -> Decimal {
  let parts = decimal_parts(bits, fraction_bits, exponent_bits, bias);
  let mut r = parts.r;
  let mut s = parts.s;
  let mut plus = parts.plus;
  let mut minus = parts.minus;
  let negative = parts.negative;
  let mut position: i32 = 0;

  // Bring the ratio into [0.1, 1). Scaling the denominator changes only the
  // decimal position; the margins must scale with it so they keep their real
  // width. Scaling the numerator moves the ratio up and the position down.
  while r.compare(&s) >= 0 {
    s.multiply_small(10);
    position += 1;
  }
  let mut ten_r = r;
  ten_r.multiply_small(10);
  while ten_r.compare(&s) < 0 {
    r.multiply_small(10);
    plus.multiply_small(10);
    minus.multiply_small(10);
    position -= 1;
    ten_r = r;
    ten_r.multiply_small(10);
  }
  let mut exponent = position - 1;

  let mut digits: [u8; 1100] = [0u8; 1100];
  let mut length: usize = 0;
  let mut rounding = false;
  while length < MAX_FLOAT_DIGITS {
    r.multiply_small(10);
    plus.multiply_small(10);
    minus.multiply_small(10);
    let mut digit: u8 = 0;
    while r.compare(&s) >= 0 && digit < 10 {
      r.subtract_assign(&s);
      digit += 1;
    }
    digits[length] = digit;
    length += 1;

    if requested > 0 {
      if length > requested {
        break;
      }
      continue;
    }

    let low = r.compare(&minus) < 0;
    let mut high_value = r;
    high_value.add_assign(&plus);
    let high = high_value.compare(&s) > 0;
    if low || high {
      if low && high {
        let mut twice = r;
        twice.multiply_small(2);
        rounding = twice.compare(&s) >= 0;
      } else {
        rounding = high;
      }
      break;
    }
  }

  if rounding {
    round_digits(&mut digits, &mut length, &mut exponent);
  }

  Decimal {
    digits: digits,
    len: length,
    exponent: exponent,
    negative: negative,
  }
}

/// Rounds the generated digits at the last one, propagating a carry.
func round_digits(digits: *mut [u8; 1100], length: *mut usize, exponent: *mut i32) {
  if (*length) == 0 {
    return;
  }
  let mut index = *length;
  while index > 0 {
    index -= 1;
    if (*digits)[index] < 9 {
      (*digits)[index] += 1;
      return;
    }
    (*digits)[index] = 0;
  }
  // Every digit carried, so the coefficient became 10^n.
  (*digits)[0] = 1;
  *length = 1;
  *exponent += 1;
}

/// Returns whether the digit at `keep` requires rounding the kept prefix.
func should_round(dec: *mut Decimal, keep: usize) -> bool {
  if keep >= (*dec).len {
    return false;
  }
  let first = (*dec).digits[keep];
  if first > 5 {
    return true;
  }
  if first < 5 {
    return false;
  }
  let mut index = keep + 1;
  while index < (*dec).len {
    if (*dec).digits[index] != 0 {
      return true;
    }
    index += 1;
  }
  keep > 0 && (*dec).digits[keep - 1] % 2 == 1
}

/// Rounds `dec` to `keep` digits, padding with zeros when it is shorter.
func truncate_decimal(dec: *mut Decimal, keep: usize) {
  if keep == 0 {
    (*dec).len = 1;
    (*dec).digits[0] = 0;
    return;
  }
  let mut index = (*dec).len;
  while index < keep && index < MAX_FLOAT_DIGITS {
    (*dec).digits[index] = 0;
    index += 1;
  }
  (*dec).len = if keep > MAX_FLOAT_DIGITS { MAX_FLOAT_DIGITS } else { keep };
}

/// Writes one float body, without the sign or outer padding.
func float_body(
  dec: *mut Decimal,
  mode: FloatMode,
  precision: Option<usize>,
  buffer: *mut [u8],
  length: *mut usize,
  tail_zeros: *mut usize,
) {
  *tail_zeros = 0;
  let mut precision_digits: usize = 0;
  let mut keep: usize = 0;
  let mut tiny = false;
  let mut has_precision = false;

  match precision {
    Option::Some(value) => {
      has_precision = true;
      precision_digits = value;
      if mode == FloatMode::Fixed {
        let needed = ((*dec).exponent as i64) + 1 + (value as i64);
        if needed <= 0 {
          tiny = true;
        } else if needed > MAX_FLOAT_DIGITS as i64 {
          keep = MAX_FLOAT_DIGITS;
        } else {
          keep = needed as usize;
        }
      } else {
        keep = value + 1;
        if keep > MAX_FLOAT_DIGITS {
          keep = MAX_FLOAT_DIGITS;
        }
      }
    }
    Option::None => {}
  }

  if has_precision && keep > 0 && !tiny {
    if should_round(dec, keep) {
      let mut kept = keep;
      round_digits(&mut (*dec).digits, &mut kept, &mut (*dec).exponent);
      (*dec).len = kept;
    }
    truncate_decimal(dec, keep);
  }

  if mode == FloatMode::Scientific {
    let shown = if precision_digits > 0 {
      if keep > MAX_FLOAT_DIGITS { MAX_FLOAT_DIGITS } else { keep }
    } else {
      (*dec).len
    };
    if shown == 0 {
      push_byte(buffer, length, '0'.to_u32() as u8);
    } else {
      push_byte(buffer, length, (*dec).digits[0] + '0'.to_u32() as u8);
    }
    if shown > 1 || precision_digits > 0 {
      push_byte(buffer, length, '.'.to_u32() as u8);
      let mut index: usize = 1;
      while index < shown {
        let digit = if index < (*dec).len { (*dec).digits[index] } else { 0 };
        push_byte(buffer, length, digit + '0'.to_u32() as u8);
        index += 1;
      }
      let shown_fraction = if shown > 1 { shown - 1 } else { 0 };
      if precision_digits > shown_fraction {
        *tail_zeros = precision_digits - shown_fraction;
      }
    }
    push_byte(buffer, length, 'e'.to_u32() as u8);
    if (*dec).exponent < 0 {
      push_byte(buffer, length, '-'.to_u32() as u8);
      push_usize(buffer, length, (-(*dec).exponent) as usize);
    } else {
      push_usize(buffer, length, (*dec).exponent as usize);
    }
    return;
  }

  if tiny {
    let mut round_up = false;
    if (*dec).exponent == -((precision_digits as i32) + 1) && (*dec).len > 0 {
      let first = (*dec).digits[0];
      if first > 5 {
        round_up = true;
      } else if first == 5 {
        let mut index: usize = 1;
        while index < (*dec).len {
          if (*dec).digits[index] != 0 {
            round_up = true;
          }
          index += 1;
        }
      }
    }
    if !round_up {
      push_byte(buffer, length, '0'.to_u32() as u8);
      if precision_digits > 0 {
        push_byte(buffer, length, '.'.to_u32() as u8);
        *tail_zeros = precision_digits;
      }
    } else if precision_digits == 0 {
      push_byte(buffer, length, '1'.to_u32() as u8);
    } else {
      push_byte(buffer, length, '0'.to_u32() as u8);
      push_byte(buffer, length, '.'.to_u32() as u8);
      push_zeros(buffer, length, precision_digits - 1);
      push_byte(buffer, length, '1'.to_u32() as u8);
    }
    return;
  }

  let exponent = (*dec).exponent;
  if exponent >= 0 {
    let integer_digits = (exponent as usize) + 1;
    let mut index: usize = 0;
    while index < integer_digits {
      let digit = if index < (*dec).len { (*dec).digits[index] } else { 0 };
      push_byte(buffer, length, digit + '0'.to_u32() as u8);
      index += 1;
    }
    let fractional = if (*dec).len > integer_digits {
      (*dec).len - integer_digits
    } else {
      0
    };
    if precision_digits > 0 || fractional > 0 {
      push_byte(buffer, length, '.'.to_u32() as u8);
      let mut fraction_index: usize = 0;
      while fraction_index < fractional {
        push_byte(
          buffer,
          length,
          (*dec).digits[integer_digits + fraction_index] + '0'.to_u32() as u8,
        );
        fraction_index += 1;
      }
      if precision_digits > fraction_index {
        *tail_zeros = precision_digits - fraction_index;
      }
    }
  } else {
    push_byte(buffer, length, '0'.to_u32() as u8);
    push_byte(buffer, length, '.'.to_u32() as u8);
    push_zeros(buffer, length, (-exponent - 1) as usize);
    let mut index: usize = 0;
    while index < (*dec).len {
      push_byte(buffer, length, (*dec).digits[index] + '0'.to_u32() as u8);
      index += 1;
    }
    let written = (-exponent - 1) as usize + index;
    if precision_digits > written {
      *tail_zeros = precision_digits - written;
    }
  }
}

func write_float(
  formatter: *mut Formatter,
  bits: u64,
  fraction_bits: u32,
  exponent_bits: u32,
  bias: i32,
  developer: bool,
  scientific: Option<char>,
) -> Result<(), Error> {
  let spec = formatter.spec();
  let infinity = decimal_infinity(bits, fraction_bits, exponent_bits);
  let is_infinite = infinity.infinite;
  let negative_inf = infinity.negative;
  let sign_bit = (bits >> ((fraction_bits + exponent_bits) as u64)) & 1;
  let mut body: [u8; 1500] = [0u8; 1500];
  let mut length: usize = 0;
  let mut tail: usize = 0;

  if is_infinite {
    push_text(&mut body, &mut length, "inf");
  } else if is_zero(bits, fraction_bits, exponent_bits) {
    push_byte(&mut body, &mut length, '0'.to_u32() as u8);
    match spec.precision {
      Option::Some(value) => {
        if value > 0 {
          push_byte(&mut body, &mut length, '.'.to_u32() as u8);
          tail = value;
        }
      }
      Option::None => {
        if developer && scientific.is_none() {
          push_byte(&mut body, &mut length, '.'.to_u32() as u8);
          push_byte(&mut body, &mut length, '0'.to_u32() as u8);
        }
      }
    }
    if scientific.is_some() {
      push_byte(&mut body, &mut length, 'e'.to_u32() as u8);
      push_byte(&mut body, &mut length, '0'.to_u32() as u8);
    }
  } else {
    let parts = decimal_parts(bits, fraction_bits, exponent_bits, bias);
    if parts.special {
      push_text(&mut body, &mut length, "NaN");
    } else {
      let mut dec = decimal_digits(
        bits,
        fraction_bits,
        exponent_bits,
        bias,
        match spec.precision {
          Option::Some(value) => value + 1,
          Option::None => 0,
        },
      );
      let mode = match scientific {
        Option::Some(_) => FloatMode::Scientific,
        Option::None => FloatMode::Fixed,
      };
      float_body(
        &mut dec,
        mode,
        spec.precision,
        &mut body,
        &mut length,
        &mut tail,
      );
      if developer && scientific.is_none() && spec.precision.is_none() {
        let mut integral = true;
        let mut index: usize = 0;
        while index < length {
          if body[index] == '.'.to_u32() as u8 {
            integral = false;
          }
          index += 1;
        }
        if integral {
          push_byte(&mut body, &mut length, '.'.to_u32() as u8);
          push_byte(&mut body, &mut length, '0'.to_u32() as u8);
        }
      }
      if let Option::Some(letter) = scientific {
        // Replace the lowercase exponent marker when the presentation asks for
        // an uppercase one.
        let mut index: usize = 0;
        while index < length {
          if body[index] == 'e'.to_u32() as u8 {
            body[index] = letter.to_u32() as u8;
          }
          index += 1;
        }
      }
    }
  }

  let negative = if is_infinite { negative_inf } else { sign_bit == 1 };
  let sign = if negative {
    '-'.to_u32() as u8
  } else {
    match spec.sign {
      Sign::Plus => '+'.to_u32() as u8,
      Sign::Space => ' '.to_u32() as u8,
      Sign::Default => 0u8,
    }
  };
  let mut marker = length;
  let mut index: usize = 0;
  while index < length {
    if body[index] == 'e'.to_u32() as u8 {
      marker = index;
      break;
    }
    index += 1;
  }
  formatter.write_segmented_field(
    sign,
    "",
    &body[0..marker],
    tail,
    &body[marker..length],
  )
}

impl Formatter {
  /// Writes a float inside its presentation's numeric layout.
  ///
  /// `bits` is the source width, 32 or 64. The human presentation keeps the
  /// shortest round-trip digits and omits a trailing `.0`.
  public func float(self: *mut Formatter, value: f64, bits: usize) -> Result<(), Error> {
    if bits == 32 {
      write_float(
        self,
        (value as f32).to_bits() as u64,
        23,
        8,
        127,
        false,
        Option::None,
      )
    } else {
      write_float(self, value.to_bits(), 52, 11, 1023, false, Option::None)
    }
  }
}

impl Format<Human> for f64 {
  func fmt(self: *f64, f: *mut Formatter) -> Result<(), Error> {
    f.float(*self, 64)
  }

  func supports(self: *f64, spec: Spec) -> bool {
    true
  }

  func kind(self: *f64) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f64) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self))
  }
}

impl Format<Developer> for f64 {
  func fmt(self: *f64, f: *mut Formatter) -> Result<(), Error> {
    write_float(f, (*self).to_bits(), 52, 11, 1023, true, Option::None)
  }

  func supports(self: *f64, spec: Spec) -> bool {
    true
  }

  func kind(self: *f64) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f64) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self))
  }
}

impl Format<LowerExp> for f64 {
  func fmt(self: *f64, f: *mut Formatter) -> Result<(), Error> {
    write_float(f, (*self).to_bits(), 52, 11, 1023, true, Option::Some('e'))
  }

  func supports(self: *f64, spec: Spec) -> bool {
    true
  }

  func kind(self: *f64) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f64) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self))
  }
}

impl Format<UpperExp> for f64 {
  func fmt(self: *f64, f: *mut Formatter) -> Result<(), Error> {
    write_float(f, (*self).to_bits(), 52, 11, 1023, true, Option::Some('E'))
  }

  func supports(self: *f64, spec: Spec) -> bool {
    true
  }

  func kind(self: *f64) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f64) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self))
  }
}

impl Format<Human> for f32 {
  func fmt(self: *f32, f: *mut Formatter) -> Result<(), Error> {
    f.float(*self as f64, 32)
  }

  func supports(self: *f32, spec: Spec) -> bool {
    true
  }

  func kind(self: *f32) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f32) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self as f64))
  }
}

impl Format<Developer> for f32 {
  func fmt(self: *f32, f: *mut Formatter) -> Result<(), Error> {
    write_float(f, (*self).to_bits() as u64, 23, 8, 127, true, Option::None)
  }

  func supports(self: *f32, spec: Spec) -> bool {
    true
  }

  func kind(self: *f32) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f32) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self as f64))
  }
}

impl Format<LowerExp> for f32 {
  func fmt(self: *f32, f: *mut Formatter) -> Result<(), Error> {
    write_float(
      f,
      (*self).to_bits() as u64,
      23,
      8,
      127,
      true,
      Option::Some('e'),
    )
  }

  func supports(self: *f32, spec: Spec) -> bool {
    true
  }

  func kind(self: *f32) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f32) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self as f64))
  }
}

impl Format<UpperExp> for f32 {
  func fmt(self: *f32, f: *mut Formatter) -> Result<(), Error> {
    write_float(
      f,
      (*self).to_bits() as u64,
      23,
      8,
      127,
      true,
      Option::Some('E'),
    )
  }

  func supports(self: *f32, spec: Spec) -> bool {
    true
  }

  func kind(self: *f32) -> ValueKind {
    ValueKind::Float
  }

  func scalar(self: *f32) -> Option<Scalar> {
    Option::Some(Scalar::Float(*self as f64))
  }
}
