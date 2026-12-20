//! Exhaustive and boundary tests for the shared integer semantics.

use seal_methods::{IntArithmeticOp as A, IntNumericMode as M, IntNumericOp as Op};

use super::{NumericFault, NumericValue, eval_int_numeric};

fn eval(
    op: Op,
    value: u128,
    width: u32,
    signed: bool,
    args: &[u128],
) -> Result<NumericValue, NumericFault> {
    eval_int_numeric(op, value, width, signed, args, None)
}

fn int_value(result: Result<NumericValue, NumericFault>) -> u128 {
    match result.expect("operation succeeds") {
        NumericValue::Int(value) => value,
        other => panic!("expected an integer, found {other:?}"),
    }
}

fn bool_value(result: Result<NumericValue, NumericFault>) -> bool {
    match result.expect("operation succeeds") {
        NumericValue::Bool(value) => value,
        other => panic!("expected a boolean, found {other:?}"),
    }
}

fn pair_bool(result: Result<NumericValue, NumericFault>) -> (u128, bool) {
    match result.expect("operation succeeds") {
        NumericValue::IntBool(value, flag) => (value, flag),
        other => panic!("expected an int/bool pair, found {other:?}"),
    }
}

fn pair_int(result: Result<NumericValue, NumericFault>) -> (u128, u128) {
    match result.expect("operation succeeds") {
        NumericValue::IntInt(first, second) => (first, second),
        other => panic!("expected an int/int pair, found {other:?}"),
    }
}

fn arithmetic(mode: M, op: A) -> Op {
    Op::Arithmetic(mode, op)
}

fn floor_sqrt(value: u128) -> u128 {
    if value < 2 {
        return value;
    }
    let bits = 128 - value.leading_zeros();
    let mut guess = 1u128 << bits.div_ceil(2);
    loop {
        let next = (guess + value / guess) / 2;
        if next >= guess {
            return guess;
        }
        guess = next;
    }
}

#[test]
fn every_u8_unary_operation_matches_the_reference() {
    for byte in 0u8..=255 {
        let value = u128::from(byte);
        assert_eq!(
            int_value(eval(Op::CountZeros, value, 8, false, &[])),
            u128::from(byte.count_zeros()),
            "count_zeros({byte})"
        );
        assert_eq!(
            int_value(eval(Op::LeadingOnes, value, 8, false, &[])),
            u128::from(byte.leading_ones()),
            "leading_ones({byte})"
        );
        assert_eq!(
            int_value(eval(Op::TrailingOnes, value, 8, false, &[])),
            u128::from(byte.trailing_ones()),
            "trailing_ones({byte})"
        );
        let bit_width = if byte == 0 {
            0
        } else {
            u8::BITS - byte.leading_zeros()
        };
        assert_eq!(
            int_value(eval(Op::BitWidth, value, 8, false, &[])),
            u128::from(bit_width),
            "bit_width({byte})"
        );
        let highest = if byte == 0 {
            0
        } else {
            1u8 << (7 - byte.leading_zeros())
        };
        assert_eq!(
            int_value(eval(Op::IsolateHighestOne, value, 8, false, &[])),
            u128::from(highest),
            "isolate_highest_one({byte})"
        );
        assert_eq!(
            int_value(eval(Op::IsolateLowestOne, value, 8, false, &[])),
            u128::from(byte & byte.wrapping_neg()),
            "isolate_lowest_one({byte})"
        );
        assert_eq!(
            int_value(eval(Op::ReverseBits, value, 8, false, &[])),
            u128::from(byte.reverse_bits()),
            "reverse_bits({byte})"
        );
        assert_eq!(
            int_value(eval(Op::Isqrt, value, 8, false, &[])),
            floor_sqrt(value),
            "isqrt({byte})"
        );
        assert_eq!(
            bool_value(eval(Op::IsPowerOfTwo, value, 8, false, &[])),
            byte != 0 && byte & (byte - 1) == 0,
            "is_power_of_two({byte})"
        );
        let next_power = match byte {
            0 | 1 => 1,
            2..=128 => byte.next_power_of_two(),
            _ => 0,
        };
        assert_eq!(
            int_value(eval(Op::NextPowerOfTwo, value, 8, false, &[])),
            u128::from(next_power),
            "next_power_of_two({byte})"
        );
        assert_eq!(
            int_value(eval(Op::AsciiToUpper, value, 8, false, &[])),
            u128::from(byte.to_ascii_uppercase()),
            "to_ascii_uppercase({byte})"
        );
        assert_eq!(
            int_value(eval(Op::AsciiToLower, value, 8, false, &[])),
            u128::from(byte.to_ascii_lowercase()),
            "to_ascii_lowercase({byte})"
        );
        let predicates = [
            (Op::IsAscii, byte.is_ascii()),
            (Op::IsAsciiAlphabetic, byte.is_ascii_alphabetic()),
            (Op::IsAsciiLowercase, byte.is_ascii_lowercase()),
            (Op::IsAsciiAlphanumeric, byte.is_ascii_alphanumeric()),
            (Op::IsAsciiDigit, byte.is_ascii_digit()),
            (Op::IsAsciiHexdigit, byte.is_ascii_hexdigit()),
            (Op::IsAsciiPunctuation, byte.is_ascii_punctuation()),
            (Op::IsAsciiGraphic, byte.is_ascii_graphic()),
            (
                Op::IsAsciiWhitespace,
                matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
            ),
            (Op::IsAsciiControl, byte.is_ascii_control()),
        ];
        for (op, expected) in predicates {
            assert_eq!(
                bool_value(eval(op, value, 8, false, &[])),
                expected,
                "{op:?}({byte})"
            );
        }
    }
}

#[test]
fn u8_binary_operations_match_the_reference() {
    for lhs in 0u8..=255 {
        for rhs in 0u8..=255 {
            let a = u128::from(lhs);
            let b = u128::from(rhs);
            assert_eq!(
                int_value(eval(Op::AbsDiff, a, 8, false, &[b])),
                u128::from(lhs.abs_diff(rhs))
            );
            assert_eq!(
                int_value(eval(Op::Midpoint, a, 8, false, &[b])),
                u128::from(((u16::from(lhs) + u16::from(rhs)) / 2) as u8)
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Wrapping, A::Add), a, 8, false, &[b])),
                u128::from(lhs.wrapping_add(rhs))
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Wrapping, A::Sub), a, 8, false, &[b])),
                u128::from(lhs.wrapping_sub(rhs))
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Wrapping, A::Mul), a, 8, false, &[b])),
                u128::from(lhs.wrapping_mul(rhs))
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Saturating, A::Add), a, 8, false, &[b])),
                u128::from(lhs.saturating_add(rhs))
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Saturating, A::Sub), a, 8, false, &[b])),
                u128::from(lhs.saturating_sub(rhs))
            );
            assert_eq!(
                int_value(eval(arithmetic(M::Saturating, A::Mul), a, 8, false, &[b])),
                u128::from(lhs.saturating_mul(rhs))
            );
            assert_eq!(
                pair_bool(eval(arithmetic(M::Overflowing, A::Add), a, 8, false, &[b])),
                {
                    let (value, flag) = lhs.overflowing_add(rhs);
                    (u128::from(value), flag)
                }
            );
            assert_eq!(
                bool_value(eval(Op::IsMultipleOf, a, 8, false, &[b])),
                if rhs == 0 { lhs == 0 } else { lhs % rhs == 0 }
            );
            let carry_in = u16::from(rhs & 1);
            let total = u16::from(lhs) + u16::from(rhs) + carry_in;
            assert_eq!(
                pair_bool(eval(Op::CarryingAdd, a, 8, false, &[b, carry_in as u128])),
                (u128::from((total & 0xff) as u8), total > 0xff)
            );
            let borrowed = u16::from(lhs).wrapping_sub(u16::from(rhs) + carry_in);
            assert_eq!(
                pair_bool(eval(Op::BorrowingSub, a, 8, false, &[b, carry_in as u128])),
                (
                    u128::from((borrowed & 0xff) as u8),
                    u16::from(rhs) + carry_in > u16::from(lhs)
                )
            );
            let carry_in = u128::from(rhs & 1);
            let product = u32::from(lhs) * u32::from(rhs) + u32::from(rhs & 1);
            assert_eq!(
                pair_int(eval(Op::CarryingMul, a, 8, false, &[b, carry_in])),
                (
                    u128::from((product & 0xff) as u8),
                    u128::from((product >> 8) as u8)
                )
            );
            let total = u32::from(lhs) * u32::from(rhs) + u32::from(rhs & 1) + u32::from(lhs);
            assert_eq!(
                pair_int(eval(Op::CarryingMulAdd, a, 8, false, &[b, carry_in, a])),
                (
                    u128::from((total & 0xff) as u8),
                    u128::from((total >> 8) as u8)
                )
            );
            if rhs != 0 {
                assert_eq!(
                    int_value(eval(arithmetic(M::Wrapping, A::Div), a, 8, false, &[b])),
                    u128::from(lhs.wrapping_div(rhs))
                );
                assert_eq!(
                    int_value(eval(arithmetic(M::Wrapping, A::Rem), a, 8, false, &[b])),
                    u128::from(lhs.wrapping_rem(rhs))
                );
                assert_eq!(
                    int_value(eval(Op::DivCeil, a, 8, false, &[b])),
                    u128::from(lhs.div_ceil_usize(rhs))
                );
            }
            if rhs != 0 {
                assert_eq!(
                    int_value(eval(Op::NextMultipleOf, a, 8, false, &[b])),
                    u128::from(lhs.wrapping_next_multiple(rhs))
                );
            }
        }
    }
}

trait ReferenceRoundings {
    fn div_ceil_usize(self, rhs: Self) -> Self;
    fn wrapping_next_multiple(self, rhs: Self) -> Self;
}

impl ReferenceRoundings for u8 {
    fn div_ceil_usize(self, rhs: Self) -> Self {
        u16::from(self).div_ceil(u16::from(rhs)) as u8
    }

    fn wrapping_next_multiple(self, rhs: Self) -> Self {
        let remainder = self % rhs;
        if remainder == 0 {
            self
        } else {
            self.wrapping_add(rhs - remainder)
        }
    }
}

#[test]
fn signed_next_multiple_of_rounds_toward_the_divisor_sign() {
    let cases: [(i8, i8, i8); 12] = [
        (-17, 8, -16),
        (7, -4, 4),
        (127, -2, 126),
        (-128, 1, -128),
        (-128, -1, -128),
        (-128, 2, -128),
        (-128, 3, -126),
        (-128, -128, -128),
        (-127, -128, -128),
        (1, -128, 0),
        (-1, -128, -128),
        (0, -128, 0),
    ];
    for (lhs, rhs, expected) in cases {
        let value = truncate_u8(lhs as u128);
        let argument = truncate_u8(rhs as u128);
        let result = eval(Op::NextMultipleOf, value, 8, true, &[argument]);
        assert_eq!(
            sign_extend_i8(int_value(result)),
            expected,
            "{lhs}.next_multiple_of({rhs})"
        );
    }
}

fn truncate_u8(value: u128) -> u128 {
    value & 0xff
}

fn sign_extend_i8(value: u128) -> i8 {
    value as u8 as i8
}

#[test]
fn u8_shift_pow_and_signed_rhs_ranges_match_the_reference() {
    for value in 0u8..=255 {
        for amount in 0u32..=12 {
            let expected_left = value.wrapping_shl(amount);
            let expected_right = value.wrapping_shr(amount);
            let pair = [u128::from(amount)];
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Wrapping, A::Shl),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                u128::from(expected_left)
            );
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Wrapping, A::Shr),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                u128::from(expected_right)
            );
            assert_eq!(
                pair_bool(eval(
                    arithmetic(M::Overflowing, A::Shl),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                (u128::from(expected_left), amount >= 8)
            );
            let unbounded_left = if amount >= 8 { 0 } else { value << amount };
            let unbounded_right = if amount >= 8 { 0 } else { value >> amount };
            assert_eq!(
                int_value(eval(Op::UnboundedShl, u128::from(value), 8, false, &pair)),
                u128::from(unbounded_left)
            );
            assert_eq!(
                int_value(eval(Op::UnboundedShr, u128::from(value), 8, false, &pair)),
                u128::from(unbounded_right)
            );
        }
        for exponent in 0u32..=10 {
            let pair = [u128::from(exponent)];
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Wrapping, A::Pow),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                u128::from(value.wrapping_pow(exponent))
            );
            let (overflowed, wrapped) = {
                let wrapped = value.wrapping_pow(exponent);
                let exact = u128::from(value).checked_pow(exponent);
                let overflow = exact.is_none_or(|exact| exact > 255);
                (overflow, wrapped)
            };
            assert_eq!(
                pair_bool(eval(
                    arithmetic(M::Overflowing, A::Pow),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                (u128::from(wrapped), overflowed)
            );
            let saturated = if overflowed { 255 } else { wrapped };
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Saturating, A::Pow),
                    u128::from(value),
                    8,
                    false,
                    &pair
                )),
                u128::from(saturated)
            );
        }
        for rhs in -128i8..=127 {
            let args = [rhs as u8 as u128];
            let signed_rhs = i16::from(rhs);
            let wide = i16::from(value);
            let sum = wide + signed_rhs;
            let add_wrapped = sum.rem_euclid(256) as u8;
            let add_overflow = !(0..=255).contains(&sum);
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Wrapping, A::AddSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                u128::from(add_wrapped)
            );
            assert_eq!(
                pair_bool(eval(
                    arithmetic(M::Overflowing, A::AddSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                (u128::from(add_wrapped), add_overflow)
            );
            let add_saturated = sum.clamp(0, 255) as u8;
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Saturating, A::AddSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                u128::from(add_saturated)
            );
            let difference = wide - signed_rhs;
            let sub_wrapped = difference.rem_euclid(256) as u8;
            let sub_overflow = !(0..=255).contains(&difference);
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Wrapping, A::SubSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                u128::from(sub_wrapped)
            );
            assert_eq!(
                pair_bool(eval(
                    arithmetic(M::Overflowing, A::SubSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                (u128::from(sub_wrapped), sub_overflow)
            );
            let sub_saturated = difference.clamp(0, 255) as u8;
            assert_eq!(
                int_value(eval(
                    arithmetic(M::Saturating, A::SubSigned),
                    u128::from(value),
                    8,
                    false,
                    &args
                )),
                u128::from(sub_saturated)
            );
        }
    }
}

#[test]
fn signed_u8_comparisons_match_the_reference() {
    for lhs in i8::MIN..=i8::MAX {
        let value = lhs as u8 as u128;
        for rhs in i8::MIN..=i8::MAX {
            let other = rhs as u8 as u128;
            let args = [other];
            assert_eq!(
                int_value(eval(Op::AbsDiff, value, 8, true, &args)),
                u128::from((i16::from(lhs) - i16::from(rhs)).unsigned_abs() as u8)
            );
            let wide_lhs = i16::from(lhs);
            let wide_rhs = i16::from(rhs);
            let midpoint = ((wide_lhs & wide_rhs) + ((wide_lhs ^ wide_rhs) >> 1)) as i8;
            let midpoint = midpoint as u8 as u128;
            assert_eq!(
                int_value(eval(Op::Midpoint, value, 8, true, &args)),
                midpoint
            );
            if rhs != 0 {
                let q = (i16::from(lhs) / i16::from(rhs)) as i8;
                let r = (i16::from(lhs) % i16::from(rhs)) as i8;
                assert_eq!(
                    int_value(eval(arithmetic(M::Wrapping, A::Div), value, 8, true, &args)),
                    q as u8 as u128
                );
                assert_eq!(
                    int_value(eval(arithmetic(M::Wrapping, A::Rem), value, 8, true, &args)),
                    r as u8 as u128
                );
                let euclid_q = i16::from(lhs).div_euclid(i16::from(rhs)) as i8;
                let euclid_r = i16::from(lhs).rem_euclid(i16::from(rhs)) as i8;
                assert_eq!(
                    int_value(eval(
                        arithmetic(M::Wrapping, A::DivEuclid),
                        value,
                        8,
                        true,
                        &args
                    )),
                    euclid_q as u8 as u128
                );
                assert_eq!(
                    int_value(eval(
                        arithmetic(M::Wrapping, A::RemEuclid),
                        value,
                        8,
                        true,
                        &args
                    )),
                    euclid_r as u8 as u128
                );
            }
        }
    }
}

#[test]
fn wider_widths_cover_boundaries_and_pairs() {
    let widths = [8u32, 16, 32, 64, 128];
    for width in widths {
        let maximum = if width == 128 {
            u128::MAX
        } else {
            (1u128 << width) - 1
        };
        let sign_bit = 1u128 << (width - 1);
        let signed_max = sign_bit - 1;
        let signed_min_bits = sign_bit;

        assert_eq!(
            pair_bool(eval(
                arithmetic(M::Overflowing, A::Add),
                maximum,
                width,
                false,
                &[1]
            )),
            (0, true)
        );
        assert_eq!(
            pair_bool(eval(
                arithmetic(M::Overflowing, A::Mul),
                maximum,
                width,
                false,
                &[maximum]
            )),
            (1, true)
        );
        assert_eq!(
            pair_bool(eval(
                arithmetic(M::Overflowing, A::Add),
                signed_max,
                width,
                true,
                &[1]
            )),
            (signed_min_bits, true)
        );
        assert_eq!(
            int_value(eval(
                arithmetic(M::Saturating, A::Add),
                maximum,
                width,
                false,
                &[1]
            )),
            maximum
        );
        assert_eq!(
            int_value(eval(
                arithmetic(M::Saturating, A::Add),
                signed_max,
                width,
                true,
                &[1]
            )),
            signed_max
        );
        assert_eq!(
            int_value(eval(
                arithmetic(M::Saturating, A::Sub),
                signed_min_bits,
                width,
                true,
                &[1]
            )),
            signed_min_bits
        );
        assert_eq!(
            int_value(eval(
                arithmetic(M::Saturating, A::Mul),
                signed_min_bits,
                width,
                true,
                &[2]
            )),
            signed_min_bits
        );
        assert_eq!(
            eval(
                arithmetic(M::Strict, A::Pow),
                2,
                width,
                false,
                &[u128::from(width)]
            ),
            Err(NumericFault::Overflow)
        );
        assert_eq!(
            eval(
                arithmetic(M::Strict, A::Shl),
                1,
                width,
                false,
                &[u128::from(width)]
            ),
            Err(NumericFault::InvalidShift)
        );
        assert_eq!(
            eval(
                arithmetic(M::Unchecked, A::Add),
                maximum,
                width,
                false,
                &[1]
            ),
            Err(NumericFault::Precondition)
        );
        assert_eq!(
            eval(Op::Isqrt, maximum, width, false, &[]),
            Ok(NumericValue::Int(floor_sqrt(maximum)))
        );
        assert_eq!(
            eval(Op::ReverseBits, 1, width, false, &[]),
            Ok(NumericValue::Int(sign_bit))
        );
        assert_eq!(
            eval(Op::ToBe, 1, width, false, &[]),
            Ok(NumericValue::Int(if width == 8 {
                1
            } else {
                1u128 << (width - 8)
            }))
        );
        assert_eq!(
            eval(Op::CarryingMul, maximum, width, false, &[maximum, 1]),
            Ok(NumericValue::IntInt(2, maximum - 1))
        );
        assert_eq!(
            eval(Op::CarryingMul, maximum, width, false, &[maximum, 0]),
            Ok(NumericValue::IntInt(1, maximum - 1))
        );
        assert_eq!(
            int_value(eval(
                Op::Arithmetic(M::Saturating, A::Div),
                signed_min_bits,
                width,
                true,
                &[u128::MAX]
            )),
            signed_max
        );
        assert_eq!(
            eval(Op::Ilog2, sign_bit | 1, width, false, &[]),
            Ok(NumericValue::Int(u128::from(width - 1)))
        );
        assert_eq!(
            eval(Op::Ilog2, 0, width, false, &[]),
            Err(NumericFault::NonPositiveLog)
        );
        assert_eq!(
            eval(Op::Isqrt, signed_min_bits, width, true, &[]),
            Err(NumericFault::NegativeSqrt)
        );
    }
}

#[test]
fn byte_orders_and_arrays_round_trip() {
    let cases = [
        (8u32, 0xABu128),
        (16, 0x1234),
        (32, 0x01020304),
        (64, 0x0102030405060708),
        (128, 0x0102030405060708090A0B0C0D0E0F10),
    ];
    for (width, value) in cases {
        let bytes = u128::from(width / 8) as usize;
        let little = eval(Op::ToLeBytes, value, width, false, &[]).expect("little-endian bytes");
        let NumericValue::Bytes(data, count) = little else {
            panic!("expected bytes");
        };
        assert_eq!(count, bytes);
        for (index, actual) in data.iter().take(bytes).enumerate() {
            assert_eq!(
                *actual,
                ((value >> (index * 8)) & 0xff) as u8,
                "byte {index} of {value:#x} at width {width}"
            );
        }
        let restored = eval_int_numeric(
            Op::FromLeBytes,
            value,
            width,
            false,
            &[],
            Some(&data[..bytes]),
        )
        .expect("little-endian restore");
        assert_eq!(restored, NumericValue::Int(value));
        let big = eval(Op::ToBe, value, width, false, &[]).expect("big-endian");
        let swapped = eval(Op::FromBe, value, width, false, &[]).expect("from big-endian");
        assert_eq!(big, swapped);
        assert_eq!(
            eval(Op::ToLe, value, width, false, &[]),
            Ok(NumericValue::Int(value))
        );
    }
    let pair = |left: u8, right: u8| {
        eval(
            Op::EqIgnoreAsciiCase,
            u128::from(left),
            8,
            false,
            &[u128::from(right)],
        )
    };
    assert_eq!(pair(b'A', b'a'), Ok(NumericValue::Bool(true)));
    assert_eq!(pair(b'Z', b'z'), Ok(NumericValue::Bool(true)));
    assert_eq!(pair(b'A', b'b'), Ok(NumericValue::Bool(false)));
    assert_eq!(pair(0xC1, 0xE1), Ok(NumericValue::Bool(false)));
}

#[test]
fn division_errors_and_logarithms_are_distinct() {
    assert_eq!(
        eval(arithmetic(M::Wrapping, A::Div), 1, 8, false, &[0]),
        Err(NumericFault::DivisionByZero)
    );
    assert_eq!(
        eval(arithmetic(M::Strict, A::Rem), 1, 8, false, &[0]),
        Err(NumericFault::DivisionByZero)
    );
    assert_eq!(
        eval(Op::NextMultipleOf, 1, 8, false, &[0]),
        Err(NumericFault::DivisionByZero)
    );
    assert_eq!(
        eval(Op::DivCeil, 1, 8, false, &[0]),
        Err(NumericFault::DivisionByZero)
    );
    assert_eq!(
        eval(Op::Ilog, 8, 8, false, &[1]),
        Err(NumericFault::InvalidLogBase)
    );
    assert_eq!(eval(Op::Ilog, 8, 8, false, &[2]), Ok(NumericValue::Int(3)));
    assert_eq!(
        eval(Op::Ilog10, 999, 16, false, &[]),
        Ok(NumericValue::Int(2))
    );
}
