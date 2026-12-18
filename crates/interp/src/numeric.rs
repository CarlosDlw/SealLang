//! Pure integer semantics shared by constant evaluation and the VM.
//!
//! Values are passed as low bits truncated to `width`. Signed operations
//! interpret those bits as a two's-complement value of the same width. The
//! module never inspects host state, so both interpreters produce identical
//! results and diagnostics.

/// A deterministic arithmetic or precondition failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericFault {
    /// A divisor or modulus was zero.
    DivisionByZero,
    /// A strict or checked operation exceeded the type range.
    Overflow,
    /// A shift amount was at least the operand width.
    InvalidShift,
    /// An unsafe operation's documented precondition was violated.
    Precondition,
    /// The requested width or operation shape is not supported.
    InvalidWidth,
}

/// Truncates `value` to `width` low bits.
pub const fn truncate(value: u128, width: u32) -> u128 {
    if width >= 128 {
        value
    } else {
        value & ((1u128 << width) - 1)
    }
}

/// Sign-extends the low `width` bits of `value` to `i128`.
pub const fn sign_extend(value: u128, width: u32) -> i128 {
    let mask = if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    };
    let value = value & mask;
    let sign = if width >= 128 {
        1u128 << 127
    } else {
        1u128 << (width - 1)
    };
    if value & sign != 0 {
        if width >= 128 {
            value as i128
        } else {
            (value | !mask) as i128
        }
    } else {
        value as i128
    }
}

/// Returns the minimum signed value representable in `width` bits.
pub const fn signed_min(width: u32) -> i128 {
    if width >= 128 {
        i128::MIN
    } else {
        -(1i128 << (width - 1))
    }
}

/// Returns the maximum signed value representable in `width` bits.
pub const fn signed_max(width: u32) -> i128 {
    if width >= 128 {
        i128::MAX
    } else {
        (1i128 << (width - 1)) - 1
    }
}

/// Returns the maximum unsigned value representable in `width` bits.
pub const fn unsigned_max(width: u32) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    }
}

/// Adds two integers and returns `(wrapped, overflowed)`.
pub const fn overflowing_add(lhs: u128, rhs: u128, width: u32, signed: bool) -> (u128, bool) {
    let lhs = truncate(lhs, width);
    let rhs = truncate(rhs, width);
    let wrapped = truncate(lhs.wrapping_add(rhs), width);
    let overflow = if signed {
        let lhs = sign_extend(lhs, width);
        let rhs = sign_extend(rhs, width);
        let sum = lhs + rhs;
        sum < signed_min(width) || sum > signed_max(width)
    } else {
        match lhs.checked_add(rhs) {
            Some(sum) => sum > unsigned_max(width),
            None => true,
        }
    };
    (wrapped, overflow)
}

/// Multiplies two fixed-width unsigned integers, widening the result.
pub const fn widening_mul(lhs: u128, rhs: u128, width: u32) -> Option<u128> {
    if width == 0 || width > 64 || width % 2 != 0 {
        return None;
    }
    let lhs = truncate(lhs, width);
    let rhs = truncate(rhs, width);
    Some(lhs.wrapping_mul(rhs))
}

/// Reinterprets the low `width` bits of `value` as a signed integer.
pub const fn cast_signed(value: u128, width: u32) -> u128 {
    truncate(value, width)
}

/// Returns the big-endian bytes of `value` in `width / 8` bytes.
pub const fn to_be_bytes(value: u128, width: u32) -> Option<[u8; 16]> {
    if width == 0 || width > 128 || width % 8 != 0 {
        return None;
    }
    let count = (width / 8) as usize;
    let mut bytes = [0u8; 16];
    let mut index = 0;
    while index < count {
        let shift = (count - 1 - index) * 8;
        bytes[index] = ((value >> shift) & 0xff) as u8;
        index += 1;
    }
    Some(bytes)
}

/// Builds an integer from big-endian bytes.
pub const fn from_be_bytes(bytes: &[u8]) -> u128 {
    let mut value = 0u128;
    let mut index = 0;
    while index < bytes.len() {
        value = (value << 8) | bytes[index] as u128;
        index += 1;
    }
    value
}

/// Returns whether `byte` is an ASCII uppercase letter.
pub const fn is_ascii_uppercase(byte: u8) -> bool {
    byte >= b'A' && byte <= b'Z'
}

/// Converts an ASCII lowercase letter to uppercase, leaving other bytes intact.
pub const fn make_ascii_uppercase(byte: u8) -> u8 {
    if byte >= b'a' && byte <= b'z' {
        byte - (b'a' - b'A')
    } else {
        byte
    }
}

/// Reinterprets an ASCII byte as a character, rejecting values above `0x7f`.
pub const fn as_ascii_unchecked(byte: u8) -> Result<char, NumericFault> {
    if byte > 0x7f {
        return Err(NumericFault::Precondition);
    }
    Ok(byte as char)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflowing_add_reports_both_signednesses() {
        assert_eq!(overflowing_add(255, 1, 8, false), (0, true));
        assert_eq!(overflowing_add(127, 1, 8, true), (0x80, true));
        assert_eq!(overflowing_add(0xff, 1, 8, true), (0, false));
        assert_eq!(overflowing_add(10, 20, 8, false), (30, false));
    }

    #[test]
    fn byte_order_round_trips_each_width() {
        for width in [8u32, 16, 32, 64, 128] {
            let value = truncate(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210, width);
            let bytes = to_be_bytes(value, width).expect("supported width");
            let count = (width / 8) as usize;
            assert_eq!(from_be_bytes(&bytes[..count]), value);
        }
    }

    #[test]
    fn ascii_helpers_match_ascii_ranges() {
        for byte in 0u8..=255 {
            assert_eq!(is_ascii_uppercase(byte), byte.is_ascii_uppercase());
            assert_eq!(make_ascii_uppercase(byte), byte.to_ascii_uppercase());
            assert_eq!(as_ascii_unchecked(byte).is_ok(), byte <= 0x7f);
        }
    }
}
