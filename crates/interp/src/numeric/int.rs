//! Extended integer operations shared by constant evaluation and the VM.

use seal_methods::{IntArithmeticOp, IntNumericMode, IntNumericOp};

use super::{
    NumericFault, eq_ignore_ascii_case, from_le_bytes, is_ascii, is_ascii_alphabetic,
    is_ascii_alphanumeric, is_ascii_control, is_ascii_digit, is_ascii_graphic, is_ascii_hexdigit,
    is_ascii_lowercase, is_ascii_punctuation, is_ascii_whitespace, sign_extend, signed_max,
    signed_min, swap_bytes, to_ascii_lowercase, to_ascii_uppercase, to_le_bytes, truncate,
    unsigned_max,
};

/// One value produced by an extended integer operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericValue {
    /// A scalar integer result.
    Int(u128),
    /// A boolean result.
    Bool(bool),
    /// A `(Same, bool)` tuple result.
    IntBool(u128, bool),
    /// A `(Same, Same)` tuple result.
    IntInt(u128, u128),
    /// A fixed byte array result with the meaningful prefix length.
    Bytes([u8; 16], usize),
}

/// Evaluates one extended integer operation.
///
/// `value` is the receiver's low `width` bits; scalar arguments use the same
/// representation. `bytes` carries a `from_*_bytes` array argument.
pub fn eval_int_numeric(
    op: IntNumericOp,
    value: u128,
    width: u32,
    signed: bool,
    args: &[u128],
    bytes: Option<&[u8]>,
) -> Result<NumericValue, NumericFault> {
    let value = truncate(value, width);
    let arg = |index: usize| args.get(index).copied().unwrap_or(0);
    match op {
        IntNumericOp::Arithmetic(mode, arithmetic) => {
            match arithmetic {
                IntArithmeticOp::Div
                | IntArithmeticOp::DivEuclid
                | IntArithmeticOp::Rem
                | IntArithmeticOp::RemEuclid => {
                    let euclid = matches!(
                        arithmetic,
                        IntArithmeticOp::DivEuclid | IntArithmeticOp::RemEuclid
                    );
                    let want_rem = matches!(
                        arithmetic,
                        IntArithmeticOp::Rem | IntArithmeticOp::RemEuclid
                    );
                    let (result, overflow) =
                        div_rem(value, arg(0), width, signed, euclid, want_rem)?;
                    if mode == IntNumericMode::Saturating {
                        let result = if overflow && signed && !want_rem {
                            truncate(signed_max(width) as u128, width)
                        } else {
                            result
                        };
                        return Ok(NumericValue::Int(result));
                    }
                    mode_result(mode, result, overflow, signed)
                }
                IntArithmeticOp::Neg => {
                    let result = truncate(0u128.wrapping_sub(value), width);
                    let min = sign_extend(value, width) == signed_min(width);
                    let overflow = if signed { min } else { value != 0 };
                    mode_result(mode, result, overflow, signed)
                }
                IntArithmeticOp::Shl | IntArithmeticOp::Shr => {
                    let amount = arg(0) as u32;
                    let left = arithmetic == IntArithmeticOp::Shl;
                    let value_result = shift_wrapping(value, width, signed, left, amount);
                    let out_of_range = amount >= width;
                    match mode {
                        IntNumericMode::Wrapping | IntNumericMode::Unchecked => {
                            if mode == IntNumericMode::Unchecked && out_of_range {
                                return Err(NumericFault::Precondition);
                            }
                            Ok(NumericValue::Int(value_result))
                        }
                        IntNumericMode::Overflowing => {
                            Ok(NumericValue::IntBool(value_result, out_of_range))
                        }
                        IntNumericMode::Strict => {
                            if out_of_range {
                                Err(NumericFault::InvalidShift)
                            } else {
                                Ok(NumericValue::Int(value_result))
                            }
                        }
                        IntNumericMode::Saturating => {
                            // Saturating shifts use the ordinary range-checked result.
                            if out_of_range {
                                Ok(NumericValue::Int(shift_saturating(
                                    value, width, signed, left,
                                )))
                            } else {
                                Ok(NumericValue::Int(value_result))
                            }
                        }
                    }
                }
                IntArithmeticOp::Pow => {
                    let exponent = arg(0) as u32;
                    let (wrapped, overflow, saturating) =
                        pow_values(value, width, signed, exponent);
                    match mode {
                        IntNumericMode::Wrapping | IntNumericMode::Unchecked => {
                            if mode == IntNumericMode::Unchecked && overflow {
                                return Err(NumericFault::Precondition);
                            }
                            Ok(NumericValue::Int(wrapped))
                        }
                        IntNumericMode::Saturating => {
                            let result = if overflow { saturating } else { wrapped };
                            Ok(NumericValue::Int(result))
                        }
                        IntNumericMode::Overflowing => Ok(NumericValue::IntBool(wrapped, overflow)),
                        IntNumericMode::Strict => {
                            if overflow {
                                Err(NumericFault::Overflow)
                            } else {
                                Ok(NumericValue::Int(wrapped))
                            }
                        }
                    }
                }
                _ => {
                    let (result, overflow) =
                        binary_arithmetic(arithmetic, value, arg(0), width, signed);
                    if mode == IntNumericMode::Unchecked && overflow {
                        return Err(NumericFault::Precondition);
                    }
                    if mode == IntNumericMode::Saturating {
                        return Ok(NumericValue::Int(saturating_binary(
                            arithmetic,
                            value,
                            arg(0),
                            width,
                            signed,
                        )));
                    }
                    mode_result(mode, result, overflow, signed)
                }
            }
        }
        IntNumericOp::AbsDiff => {
            let other = truncate(arg(0), width);
            let greater = if signed {
                sign_extend(value, width) >= sign_extend(other, width)
            } else {
                value >= other
            };
            let (high, low) = if greater {
                (value, other)
            } else {
                (other, value)
            };
            Ok(NumericValue::Int(truncate(high.wrapping_sub(low), width)))
        }
        IntNumericOp::Midpoint => {
            let other = truncate(arg(0), width);
            let result = if signed {
                let lhs = sign_extend(value, width);
                let rhs = sign_extend(other, width);
                let midpoint = (lhs & rhs).wrapping_add((lhs ^ rhs) >> 1);
                truncate(midpoint as u128, width)
            } else {
                let midpoint = (value & other).wrapping_add((value ^ other) >> 1);
                truncate(midpoint, width)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::DivCeil => {
            let other = truncate(arg(0), width);
            Ok(NumericValue::Int(div_ceil(value, other, width, signed)?))
        }
        IntNumericOp::NextMultipleOf => {
            let other = truncate(arg(0), width);
            if other == 0 {
                return Err(NumericFault::DivisionByZero);
            }
            let result = if signed {
                let lhs = sign_extend(value, width);
                let rhs = sign_extend(other, width);
                let remainder = lhs % rhs;
                let next = if remainder == 0 {
                    lhs
                } else if rhs > 0 {
                    let delta = if remainder > 0 {
                        rhs - remainder
                    } else {
                        -remainder
                    };
                    lhs.wrapping_add(delta)
                } else {
                    let euclid = if remainder > 0 {
                        remainder
                    } else {
                        remainder - rhs
                    };
                    lhs.wrapping_sub(euclid)
                };
                truncate(next as u128, width)
            } else {
                let remainder = value % other;
                let next = if remainder == 0 {
                    value
                } else {
                    value.wrapping_add(other - remainder)
                };
                truncate(next, width)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::IsMultipleOf => {
            let other = truncate(arg(0), width);
            if other == 0 {
                return Ok(NumericValue::Bool(value == 0));
            }
            let is_multiple = if signed {
                sign_extend(value, width) % sign_extend(other, width) == 0
            } else {
                value % other == 0
            };
            Ok(NumericValue::Bool(is_multiple))
        }
        IntNumericOp::NextPowerOfTwo => {
            let maximum = unsigned_max(width);
            let result = if value <= 1 {
                1 & maximum
            } else if value > (1u128 << (width - 1)) {
                0
            } else {
                let next = value - 1;
                let mut shift = 1u32;
                let mut result = next;
                while shift < width {
                    result |= result >> shift;
                    shift *= 2;
                }
                truncate(result + 1, width)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::IsPowerOfTwo => {
            Ok(NumericValue::Bool(value != 0 && value & (value - 1) == 0))
        }
        IntNumericOp::Isqrt => {
            if signed && sign_extend(value, width) < 0 {
                return Err(NumericFault::NegativeSqrt);
            }
            Ok(NumericValue::Int(truncate(isqrt_u128(value), width)))
        }
        IntNumericOp::Ilog2 | IntNumericOp::Ilog10 | IntNumericOp::Ilog => {
            let scalar = if signed {
                let extended = sign_extend(value, width);
                if extended <= 0 {
                    return Err(NumericFault::NonPositiveLog);
                }
                extended as u128
            } else {
                if value == 0 {
                    return Err(NumericFault::NonPositiveLog);
                }
                value
            };
            let result = match op {
                IntNumericOp::Ilog2 => scalar.ilog2(),
                IntNumericOp::Ilog10 => {
                    let mut result = 0u32;
                    let mut current = scalar;
                    while current >= 10 {
                        current /= 10;
                        result += 1;
                    }
                    result
                }
                _ => {
                    let base = if signed {
                        let extended = sign_extend(arg(0), width);
                        if extended < 2 {
                            return Err(NumericFault::InvalidLogBase);
                        }
                        extended as u128
                    } else {
                        let raw = truncate(arg(0), width);
                        if raw < 2 {
                            return Err(NumericFault::InvalidLogBase);
                        }
                        raw
                    };
                    let mut result = 0u32;
                    let mut current = scalar;
                    while current >= base {
                        current /= base;
                        result += 1;
                    }
                    result
                }
            };
            Ok(NumericValue::Int(u128::from(result)))
        }
        IntNumericOp::CountZeros => {
            let ones = u32::from(value.count_ones() as u16);
            Ok(NumericValue::Int(u128::from(width - ones)))
        }
        IntNumericOp::LeadingOnes => {
            let inverted = truncate(!value, width);
            let result = if inverted == 0 {
                width
            } else {
                inverted.leading_zeros() - (128 - width)
            };
            Ok(NumericValue::Int(u128::from(result)))
        }
        IntNumericOp::TrailingOnes => {
            let inverted = truncate(!value, width);
            let result = if inverted == 0 {
                width
            } else {
                inverted.trailing_zeros()
            };
            Ok(NumericValue::Int(u128::from(result)))
        }
        IntNumericOp::BitWidth => {
            let result = if value == 0 {
                0
            } else {
                128 - value.leading_zeros()
            };
            Ok(NumericValue::Int(u128::from(result)))
        }
        IntNumericOp::IsolateHighestOne => {
            let result = if value == 0 {
                0
            } else {
                let width_used = 128 - value.leading_zeros();
                1u128 << (width_used - 1)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::IsolateLowestOne => Ok(NumericValue::Int(truncate(
            value & value.wrapping_neg(),
            width,
        ))),
        IntNumericOp::ReverseBits => {
            let reversed = if width == 128 {
                value.reverse_bits()
            } else {
                value.reverse_bits() >> (128 - width)
            };
            Ok(NumericValue::Int(reversed))
        }
        IntNumericOp::UnboundedShl => {
            let amount = arg(0) as u32;
            let result = if amount >= width {
                0
            } else {
                truncate(value << amount, width)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::UnboundedShr => {
            let amount = arg(0) as u32;
            let result = if amount >= width {
                if signed && (value >> (width - 1)) & 1 == 1 {
                    truncate(u128::MAX, width)
                } else {
                    0
                }
            } else if signed {
                truncate((sign_extend(value, width) >> amount) as u128, width)
            } else {
                truncate(value >> amount, width)
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::ToBe | IntNumericOp::FromBe | IntNumericOp::ToLe | IntNumericOp::FromLe => {
            let result = match op {
                IntNumericOp::ToBe | IntNumericOp::FromBe => swap_bytes(value, width),
                _ => value,
            };
            Ok(NumericValue::Int(result))
        }
        IntNumericOp::ToLeBytes | IntNumericOp::ToNeBytes => {
            let Some(bytes) = to_le_bytes(value, width) else {
                return Err(NumericFault::InvalidWidth);
            };
            Ok(NumericValue::Bytes(bytes, (width / 8) as usize))
        }
        IntNumericOp::FromLeBytes | IntNumericOp::FromNeBytes => {
            let Some(bytes) = bytes else {
                return Err(NumericFault::Precondition);
            };
            Ok(NumericValue::Int(truncate(from_le_bytes(bytes), width)))
        }
        IntNumericOp::CarryingAdd => {
            let rhs = truncate(arg(0), width);
            let carry = arg(1) != 0;
            let (partial, first) = value.overflowing_add(rhs);
            let (result, second) = partial.overflowing_add(u128::from(carry));
            let overflow = first || second || result > unsigned_max(width);
            Ok(NumericValue::IntBool(truncate(result, width), overflow))
        }
        IntNumericOp::BorrowingSub => {
            let rhs = truncate(arg(0), width);
            let borrow = arg(1) != 0;
            if width >= 128 {
                let (partial, first) = value.overflowing_sub(rhs);
                let (result, second) = partial.overflowing_sub(u128::from(borrow));
                Ok(NumericValue::IntBool(result, first || second))
            } else {
                let sub = rhs + u128::from(borrow);
                let underflow = value < sub;
                Ok(NumericValue::IntBool(
                    truncate(value.wrapping_sub(sub), width),
                    underflow,
                ))
            }
        }
        IntNumericOp::CarryingMul => {
            let rhs = truncate(arg(0), width);
            let carry = truncate(arg(1), width);
            let (low, high) = carrying_mul(value, rhs, carry, width);
            Ok(NumericValue::IntInt(low, high))
        }
        IntNumericOp::CarryingMulAdd => {
            let rhs = truncate(arg(0), width);
            let carry = truncate(arg(1), width);
            let add = truncate(arg(2), width);
            let (low, high) = carrying_mul(value, rhs, carry, width);
            let (raw, host_overflow) = low.overflowing_add(add);
            let carry_out = host_overflow || raw > unsigned_max(width);
            let result_low = truncate(raw, width);
            let result_high = if carry_out {
                truncate(high.wrapping_add(1), width)
            } else {
                high
            };
            Ok(NumericValue::IntInt(result_low, result_high))
        }
        IntNumericOp::IsAscii
        | IntNumericOp::AsciiToUpper
        | IntNumericOp::AsciiToLower
        | IntNumericOp::EqIgnoreAsciiCase
        | IntNumericOp::IsAsciiAlphabetic
        | IntNumericOp::IsAsciiLowercase
        | IntNumericOp::IsAsciiAlphanumeric
        | IntNumericOp::IsAsciiDigit
        | IntNumericOp::IsAsciiHexdigit
        | IntNumericOp::IsAsciiPunctuation
        | IntNumericOp::IsAsciiGraphic
        | IntNumericOp::IsAsciiWhitespace
        | IntNumericOp::IsAsciiControl => {
            let byte = value as u8;
            let other = arg(0) as u8;
            let result = match op {
                IntNumericOp::IsAscii => NumericValue::Bool(is_ascii(byte)),
                IntNumericOp::AsciiToUpper => {
                    NumericValue::Int(u128::from(to_ascii_uppercase(byte)))
                }
                IntNumericOp::AsciiToLower => {
                    NumericValue::Int(u128::from(to_ascii_lowercase(byte)))
                }
                IntNumericOp::EqIgnoreAsciiCase => {
                    NumericValue::Bool(eq_ignore_ascii_case(byte, other))
                }
                IntNumericOp::IsAsciiAlphabetic => NumericValue::Bool(is_ascii_alphabetic(byte)),
                IntNumericOp::IsAsciiLowercase => NumericValue::Bool(is_ascii_lowercase(byte)),
                IntNumericOp::IsAsciiAlphanumeric => {
                    NumericValue::Bool(is_ascii_alphanumeric(byte))
                }
                IntNumericOp::IsAsciiDigit => NumericValue::Bool(is_ascii_digit(byte)),
                IntNumericOp::IsAsciiHexdigit => NumericValue::Bool(is_ascii_hexdigit(byte)),
                IntNumericOp::IsAsciiPunctuation => NumericValue::Bool(is_ascii_punctuation(byte)),
                IntNumericOp::IsAsciiGraphic => NumericValue::Bool(is_ascii_graphic(byte)),
                IntNumericOp::IsAsciiWhitespace => NumericValue::Bool(is_ascii_whitespace(byte)),
                IntNumericOp::IsAsciiControl => NumericValue::Bool(is_ascii_control(byte)),
                _ => unreachable!(),
            };
            Ok(result)
        }
    }
}

fn mode_result(
    mode: IntNumericMode,
    result: u128,
    overflow: bool,
    _signed: bool,
) -> Result<NumericValue, NumericFault> {
    match mode {
        IntNumericMode::Overflowing => Ok(NumericValue::IntBool(result, overflow)),
        IntNumericMode::Strict => {
            if overflow {
                Err(NumericFault::Overflow)
            } else {
                Ok(NumericValue::Int(result))
            }
        }
        IntNumericMode::Unchecked => {
            if overflow {
                Err(NumericFault::Overflow)
            } else {
                Ok(NumericValue::Int(result))
            }
        }
        _ => Ok(NumericValue::Int(result)),
    }
}

fn binary_arithmetic(
    op: IntArithmeticOp,
    lhs: u128,
    rhs: u128,
    width: u32,
    signed: bool,
) -> (u128, bool) {
    let signed_rhs = matches!(op, IntArithmeticOp::AddSigned | IntArithmeticOp::SubSigned);
    let subtract = matches!(op, IntArithmeticOp::Sub | IntArithmeticOp::SubSigned);
    let multiply = op == IntArithmeticOp::Mul;
    if signed {
        let lhs = sign_extend(lhs, width);
        let rhs = sign_extend(truncate(rhs, width), width);
        let (raw, host_overflow) = if multiply {
            match lhs.checked_mul(rhs) {
                Some(value) => (value, false),
                None => (lhs.wrapping_mul(rhs), true),
            }
        } else if subtract {
            match lhs.checked_sub(rhs) {
                Some(value) => (value, false),
                None => (lhs.wrapping_sub(rhs), true),
            }
        } else {
            match lhs.checked_add(rhs) {
                Some(value) => (value, false),
                None => (lhs.wrapping_add(rhs), true),
            }
        };
        let minimum = signed_min(width);
        let maximum = signed_max(width);
        let overflow = host_overflow || raw < minimum || raw > maximum;
        (truncate(raw as u128, width), overflow)
    } else if signed_rhs {
        let rhs = sign_extend(truncate(rhs, width), width);
        let maximum = unsigned_max(width);
        let (result, overflow) = if rhs >= 0 {
            let magnitude = rhs as u128;
            if subtract {
                (lhs.wrapping_sub(magnitude), lhs < magnitude)
            } else {
                (
                    truncate(lhs.wrapping_add(magnitude), width),
                    lhs > maximum - magnitude,
                )
            }
        } else {
            let magnitude = rhs.unsigned_abs();
            if subtract {
                (
                    truncate(lhs.wrapping_add(magnitude), width),
                    lhs > maximum - magnitude,
                )
            } else {
                (lhs.wrapping_sub(magnitude), lhs < magnitude)
            }
        };
        (truncate(result, width), overflow)
    } else {
        let rhs = truncate(rhs, width);
        let maximum = unsigned_max(width);
        let (raw, host_overflow) = if multiply {
            match lhs.checked_mul(rhs) {
                Some(value) => (value, false),
                None => (lhs.wrapping_mul(rhs), true),
            }
        } else if subtract {
            (lhs.wrapping_sub(rhs), lhs < rhs)
        } else {
            match lhs.checked_add(rhs) {
                Some(value) => (value, false),
                None => (lhs.wrapping_add(rhs), true),
            }
        };
        let overflow = host_overflow || raw > maximum;
        (truncate(raw, width), overflow)
    }
}

fn saturating_binary(op: IntArithmeticOp, lhs: u128, rhs: u128, width: u32, signed: bool) -> u128 {
    if signed {
        let lhs = sign_extend(lhs, width);
        let rhs = sign_extend(truncate(rhs, width), width);
        let result = match op {
            IntArithmeticOp::Mul => lhs.saturating_mul(rhs),
            IntArithmeticOp::Sub | IntArithmeticOp::SubSigned => lhs.saturating_sub(rhs),
            _ => lhs.saturating_add(rhs),
        };
        let minimum = signed_min(width);
        let maximum = signed_max(width);
        truncate(result.clamp(minimum, maximum) as u128, width)
    } else if matches!(op, IntArithmeticOp::AddSigned | IntArithmeticOp::SubSigned) {
        let rhs = sign_extend(truncate(rhs, width), width);
        let maximum = unsigned_max(width);
        if matches!(op, IntArithmeticOp::AddSigned) {
            if rhs >= 0 {
                lhs.saturating_add(rhs as u128).min(maximum)
            } else {
                lhs.saturating_sub(rhs.unsigned_abs())
            }
        } else if rhs >= 0 {
            lhs.saturating_sub(rhs as u128)
        } else {
            lhs.saturating_add(rhs.unsigned_abs()).min(maximum)
        }
    } else {
        let rhs = truncate(rhs, width);
        let maximum = unsigned_max(width);
        let result = match op {
            IntArithmeticOp::Mul => lhs.saturating_mul(rhs),
            IntArithmeticOp::Sub | IntArithmeticOp::SubSigned => lhs.saturating_sub(rhs),
            _ => lhs.saturating_add(rhs),
        };
        result.min(maximum)
    }
}

fn div_rem(
    lhs: u128,
    rhs: u128,
    width: u32,
    signed: bool,
    euclid: bool,
    want_rem: bool,
) -> Result<(u128, bool), NumericFault> {
    if signed {
        let lhs = sign_extend(lhs, width);
        let rhs = sign_extend(truncate(rhs, width), width);
        if rhs == 0 {
            return Err(NumericFault::DivisionByZero);
        }
        if lhs == signed_min(width) && rhs == -1 {
            let result = if want_rem {
                0
            } else {
                truncate(lhs as u128, width)
            };
            return Ok((result, true));
        }
        let result = if euclid {
            if want_rem {
                lhs.rem_euclid(rhs)
            } else {
                lhs.div_euclid(rhs)
            }
        } else if want_rem {
            lhs % rhs
        } else {
            lhs / rhs
        };
        Ok((truncate(result as u128, width), false))
    } else {
        let rhs = truncate(rhs, width);
        if rhs == 0 {
            return Err(NumericFault::DivisionByZero);
        }
        let result = if want_rem { lhs % rhs } else { lhs / rhs };
        Ok((truncate(result, width), false))
    }
}

fn shift_wrapping(value: u128, width: u32, signed: bool, left: bool, amount: u32) -> u128 {
    let shift = amount % width;
    if left {
        truncate(value << shift, width)
    } else if signed {
        truncate((sign_extend(value, width) >> shift) as u128, width)
    } else {
        truncate(value >> shift, width)
    }
}

fn shift_saturating(value: u128, width: u32, signed: bool, left: bool) -> u128 {
    if left {
        0
    } else if signed && (value >> (width - 1)) & 1 == 1 {
        truncate(u128::MAX, width)
    } else {
        0
    }
}

fn pow_wrapping(base: u128, exponent: u32, width: u32) -> u128 {
    let mut result = 1u128;
    let mut factor = truncate(base, width);
    let mut remaining = exponent;
    while remaining > 0 {
        if remaining & 1 == 1 {
            result = truncate(result.wrapping_mul(factor), width);
        }
        factor = truncate(factor.wrapping_mul(factor), width);
        remaining >>= 1;
    }
    truncate(result, width)
}

fn pow_values(base: u128, width: u32, signed: bool, exponent: u32) -> (u128, bool, u128) {
    let wrapped = pow_wrapping(base, exponent, width);
    if signed {
        let signed_base = sign_extend(base, width);
        let negative = signed_base < 0 && exponent % 2 == 1;
        let magnitude = signed_base.unsigned_abs();
        let limit = if negative {
            1u128 << (width - 1)
        } else {
            signed_max(width) as u128
        };
        let overflow = match magnitude.checked_pow(exponent) {
            Some(_) if exponent == 0 => false,
            Some(power) => power > limit,
            None => true,
        };
        let saturation = if negative {
            truncate(signed_min(width) as u128, width)
        } else {
            truncate(signed_max(width) as u128, width)
        };
        (wrapped, overflow, saturation)
    } else {
        let maximum = unsigned_max(width);
        let overflow = match base.checked_pow(exponent) {
            Some(power) => power > maximum,
            None => true,
        };
        (wrapped, overflow, maximum)
    }
}

fn div_ceil(lhs: u128, rhs: u128, width: u32, signed: bool) -> Result<u128, NumericFault> {
    if signed {
        let lhs = sign_extend(lhs, width);
        let rhs = sign_extend(truncate(rhs, width), width);
        if rhs == 0 {
            return Err(NumericFault::DivisionByZero);
        }
        if lhs == signed_min(width) && rhs == -1 {
            return Ok(truncate(lhs as u128, width));
        }
        let quotient = lhs / rhs;
        let remainder = lhs % rhs;
        let adjusted = if remainder != 0 && ((remainder > 0) == (rhs > 0)) {
            quotient.wrapping_add(1)
        } else {
            quotient
        };
        Ok(truncate(adjusted as u128, width))
    } else {
        let rhs = truncate(rhs, width);
        if rhs == 0 {
            return Err(NumericFault::DivisionByZero);
        }
        let mut quotient = lhs / rhs;
        if lhs % rhs != 0 {
            quotient = truncate(quotient.wrapping_add(1), width);
        }
        Ok(quotient)
    }
}

fn isqrt_u128(number: u128) -> u128 {
    if number < 2 {
        return number;
    }
    let bits = 128 - number.leading_zeros();
    let mut guess = 1u128 << bits.div_ceil(2);
    loop {
        let next = (guess + number / guess) / 2;
        if next >= guess {
            return guess;
        }
        guess = next;
    }
}

fn mul_wide(lhs: u128, rhs: u128) -> (u128, u128) {
    let mask = u128::from(u64::MAX);
    let lhs_low = lhs & mask;
    let lhs_high = lhs >> 64;
    let rhs_low = rhs & mask;
    let rhs_high = rhs >> 64;
    let low_product = lhs_low * rhs_low;
    let cross_low = lhs_low * rhs_high;
    let cross_high = lhs_high * rhs_low;
    let high_product = lhs_high * rhs_high;
    let middle = (low_product >> 64) + (cross_low & mask) + (cross_high & mask);
    let low = (low_product & mask) | ((middle & mask) << 64);
    let high = high_product
        .wrapping_add(cross_low >> 64)
        .wrapping_add(cross_high >> 64)
        .wrapping_add(middle >> 64);
    (low, high)
}

fn carrying_mul(lhs: u128, rhs: u128, carry: u128, width: u32) -> (u128, u128) {
    if width >= 128 {
        let (mut low, high) = mul_wide(lhs, rhs);
        let (sum, overflow) = low.overflowing_add(carry);
        low = sum;
        let high = if overflow { high.wrapping_add(1) } else { high };
        return (low, high);
    }
    let product = lhs * rhs + carry;
    (truncate(product, width), truncate(product >> width, width))
}
