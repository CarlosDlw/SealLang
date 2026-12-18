//! Integer and ASCII byte catalog entries.

use super::{
    BYTE_ARRAY_ONE, NONE, SELF_BOOL, SELF_ONE, SELF_THREE, SELF_TWO, U32_ONE, method,
    unsafe_method, with_domain,
};
use crate::op::{IntArithmeticOp as A, IntNumericMode as M, IntNumericOp as N, IntrinsicOp};
use crate::signature::{MethodDef, MethodDomain, MethodOwner, ReceiverMode, ReturnKind};

const OVERFLOWING: &[ReturnKind] = &[ReturnKind::Same, ReturnKind::Bool];
const WIDE_PAIR: &[ReturnKind] = &[ReturnKind::Same, ReturnKind::Same];

macro_rules! int_value {
    ($name:literal, $params:expr, $ret:expr, $op:expr) => {
        method(
            MethodOwner::Int,
            $name,
            ReceiverMode::Value,
            $params,
            $ret,
            IntrinsicOp::IntNumeric($op),
        )
    };
}

macro_rules! uint_value {
    ($name:literal, $params:expr, $ret:expr, $op:expr) => {
        method(
            MethodOwner::Uint,
            $name,
            ReceiverMode::Value,
            $params,
            $ret,
            IntrinsicOp::IntNumeric($op),
        )
    };
}

macro_rules! unchecked_int {
    ($name:literal, $params:expr, $op:expr) => {
        unsafe_method(
            MethodOwner::Int,
            $name,
            ReceiverMode::Value,
            $params,
            ReturnKind::Same,
            IntrinsicOp::IntNumeric($op),
        )
    };
}

macro_rules! unchecked_uint {
    ($name:literal, $params:expr, $op:expr) => {
        unsafe_method(
            MethodOwner::Uint,
            $name,
            ReceiverMode::Value,
            $params,
            ReturnKind::Same,
            IntrinsicOp::IntNumeric($op),
        )
    };
}

pub(crate) const ENTRIES: &[MethodDef] = &[
    method(
        MethodOwner::Int,
        "abs",
        ReceiverMode::Value,
        NONE,
        ReturnKind::Same,
        IntrinsicOp::IntAbs,
    ),
    method(
        MethodOwner::Int,
        "signum",
        ReceiverMode::Value,
        NONE,
        ReturnKind::Same,
        IntrinsicOp::IntSignum,
    ),
    method(
        MethodOwner::Int,
        "min",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntMin,
    ),
    method(
        MethodOwner::Int,
        "max",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntMax,
    ),
    method(
        MethodOwner::Int,
        "clamp",
        ReceiverMode::Value,
        SELF_TWO,
        ReturnKind::Same,
        IntrinsicOp::IntClamp,
    ),
    method(
        MethodOwner::Int,
        "wrapping_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingAdd,
    ),
    method(
        MethodOwner::Int,
        "wrapping_sub",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingSub,
    ),
    method(
        MethodOwner::Int,
        "wrapping_mul",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingMul,
    ),
    method(
        MethodOwner::Int,
        "saturating_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingAdd,
    ),
    method(
        MethodOwner::Int,
        "saturating_sub",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingSub,
    ),
    method(
        MethodOwner::Int,
        "saturating_mul",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingMul,
    ),
    method(
        MethodOwner::Int,
        "count_ones",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntCountOnes,
    ),
    method(
        MethodOwner::Int,
        "leading_zeros",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntLeadingZeros,
    ),
    method(
        MethodOwner::Int,
        "trailing_zeros",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntTrailingZeros,
    ),
    method(
        MethodOwner::Int,
        "rotate_left",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntRotateLeft,
    ),
    method(
        MethodOwner::Int,
        "rotate_right",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntRotateRight,
    ),
    method(
        MethodOwner::Int,
        "swap_bytes",
        ReceiverMode::Value,
        NONE,
        ReturnKind::Same,
        IntrinsicOp::IntSwapBytes,
    ),
    method(
        MethodOwner::Int,
        "overflowing_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        IntrinsicOp::IntOverflowingAdd,
    ),
    method(
        MethodOwner::Int,
        "to_be_bytes",
        ReceiverMode::Value,
        NONE,
        ReturnKind::ByteArray,
        IntrinsicOp::IntToBeBytes,
    ),
    method(
        MethodOwner::Int,
        "from_be_bytes",
        ReceiverMode::Value,
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntFromBeBytes,
    ),
    method(
        MethodOwner::Int,
        "cast_signed",
        ReceiverMode::Value,
        NONE,
        ReturnKind::SignedSame,
        IntrinsicOp::IntCastSigned,
    ),
    method(
        MethodOwner::Uint,
        "min",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntMin,
    ),
    method(
        MethodOwner::Uint,
        "max",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntMax,
    ),
    method(
        MethodOwner::Uint,
        "clamp",
        ReceiverMode::Value,
        SELF_TWO,
        ReturnKind::Same,
        IntrinsicOp::IntClamp,
    ),
    method(
        MethodOwner::Uint,
        "wrapping_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingAdd,
    ),
    method(
        MethodOwner::Uint,
        "wrapping_sub",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingSub,
    ),
    method(
        MethodOwner::Uint,
        "wrapping_mul",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntWrappingMul,
    ),
    method(
        MethodOwner::Uint,
        "saturating_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingAdd,
    ),
    method(
        MethodOwner::Uint,
        "saturating_sub",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingSub,
    ),
    method(
        MethodOwner::Uint,
        "saturating_mul",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntSaturatingMul,
    ),
    method(
        MethodOwner::Uint,
        "count_ones",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntCountOnes,
    ),
    method(
        MethodOwner::Uint,
        "leading_zeros",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntLeadingZeros,
    ),
    method(
        MethodOwner::Uint,
        "trailing_zeros",
        ReceiverMode::Value,
        NONE,
        ReturnKind::U32,
        IntrinsicOp::IntTrailingZeros,
    ),
    method(
        MethodOwner::Uint,
        "rotate_left",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntRotateLeft,
    ),
    method(
        MethodOwner::Uint,
        "rotate_right",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntRotateRight,
    ),
    method(
        MethodOwner::Uint,
        "swap_bytes",
        ReceiverMode::Value,
        NONE,
        ReturnKind::Same,
        IntrinsicOp::IntSwapBytes,
    ),
    method(
        MethodOwner::Uint,
        "overflowing_add",
        ReceiverMode::Value,
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        IntrinsicOp::IntOverflowingAdd,
    ),
    method(
        MethodOwner::Uint,
        "to_be_bytes",
        ReceiverMode::Value,
        NONE,
        ReturnKind::ByteArray,
        IntrinsicOp::IntToBeBytes,
    ),
    method(
        MethodOwner::Uint,
        "from_be_bytes",
        ReceiverMode::Value,
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntFromBeBytes,
    ),
    method(
        MethodOwner::Uint,
        "cast_signed",
        ReceiverMode::Value,
        NONE,
        ReturnKind::SignedSame,
        IntrinsicOp::IntCastSigned,
    ),
    with_domain(
        method(
            MethodOwner::Uint,
            "widening_mul",
            ReceiverMode::Value,
            SELF_ONE,
            ReturnKind::WidenedSame,
            IntrinsicOp::IntWideningMul,
        ),
        MethodDomain::FixedWidthAtMost(64),
    ),
    int_value!("abs_diff", SELF_ONE, ReturnKind::UnsignedSame, N::AbsDiff),
    uint_value!("abs_diff", SELF_ONE, ReturnKind::Same, N::AbsDiff),
    int_value!("midpoint", SELF_ONE, ReturnKind::Same, N::Midpoint),
    uint_value!("midpoint", SELF_ONE, ReturnKind::Same, N::Midpoint),
    int_value!(
        "pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Pow)
    ),
    uint_value!(
        "pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Pow)
    ),
    int_value!("isqrt", NONE, ReturnKind::Same, N::Isqrt),
    uint_value!("isqrt", NONE, ReturnKind::Same, N::Isqrt),
    int_value!(
        "div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::DivEuclid)
    ),
    uint_value!(
        "div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::DivEuclid)
    ),
    int_value!(
        "rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::RemEuclid)
    ),
    uint_value!(
        "rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::RemEuclid)
    ),
    int_value!("div_ceil", SELF_ONE, ReturnKind::Same, N::DivCeil),
    uint_value!("div_ceil", SELF_ONE, ReturnKind::Same, N::DivCeil),
    int_value!(
        "next_multiple_of",
        SELF_ONE,
        ReturnKind::Same,
        N::NextMultipleOf
    ),
    uint_value!(
        "next_multiple_of",
        SELF_ONE,
        ReturnKind::Same,
        N::NextMultipleOf
    ),
    int_value!(
        "is_multiple_of",
        SELF_ONE,
        ReturnKind::Bool,
        N::IsMultipleOf
    ),
    uint_value!(
        "is_multiple_of",
        SELF_ONE,
        ReturnKind::Bool,
        N::IsMultipleOf
    ),
    uint_value!(
        "next_power_of_two",
        NONE,
        ReturnKind::Same,
        N::NextPowerOfTwo
    ),
    int_value!("is_power_of_two", NONE, ReturnKind::Bool, N::IsPowerOfTwo),
    uint_value!("is_power_of_two", NONE, ReturnKind::Bool, N::IsPowerOfTwo),
    int_value!("count_zeros", NONE, ReturnKind::U32, N::CountZeros),
    uint_value!("count_zeros", NONE, ReturnKind::U32, N::CountZeros),
    int_value!("leading_ones", NONE, ReturnKind::U32, N::LeadingOnes),
    uint_value!("leading_ones", NONE, ReturnKind::U32, N::LeadingOnes),
    int_value!("trailing_ones", NONE, ReturnKind::U32, N::TrailingOnes),
    uint_value!("trailing_ones", NONE, ReturnKind::U32, N::TrailingOnes),
    int_value!("bit_width", NONE, ReturnKind::U32, N::BitWidth),
    uint_value!("bit_width", NONE, ReturnKind::U32, N::BitWidth),
    int_value!(
        "isolate_highest_one",
        NONE,
        ReturnKind::Same,
        N::IsolateHighestOne
    ),
    uint_value!(
        "isolate_highest_one",
        NONE,
        ReturnKind::Same,
        N::IsolateHighestOne
    ),
    int_value!(
        "isolate_lowest_one",
        NONE,
        ReturnKind::Same,
        N::IsolateLowestOne
    ),
    uint_value!(
        "isolate_lowest_one",
        NONE,
        ReturnKind::Same,
        N::IsolateLowestOne
    ),
    int_value!("reverse_bits", NONE, ReturnKind::Same, N::ReverseBits),
    uint_value!("reverse_bits", NONE, ReturnKind::Same, N::ReverseBits),
    int_value!("unbounded_shl", U32_ONE, ReturnKind::Same, N::UnboundedShl),
    uint_value!("unbounded_shl", U32_ONE, ReturnKind::Same, N::UnboundedShl),
    int_value!("unbounded_shr", U32_ONE, ReturnKind::Same, N::UnboundedShr),
    uint_value!("unbounded_shr", U32_ONE, ReturnKind::Same, N::UnboundedShr),
    int_value!("to_be", NONE, ReturnKind::Same, N::ToBe),
    uint_value!("to_be", NONE, ReturnKind::Same, N::ToBe),
    int_value!("to_le", NONE, ReturnKind::Same, N::ToLe),
    uint_value!("to_le", NONE, ReturnKind::Same, N::ToLe),
    int_value!("from_be", NONE, ReturnKind::Same, N::FromBe),
    uint_value!("from_be", NONE, ReturnKind::Same, N::FromBe),
    int_value!("from_le", NONE, ReturnKind::Same, N::FromLe),
    uint_value!("from_le", NONE, ReturnKind::Same, N::FromLe),
    int_value!("to_le_bytes", NONE, ReturnKind::ByteArray, N::ToLeBytes),
    uint_value!("to_le_bytes", NONE, ReturnKind::ByteArray, N::ToLeBytes),
    int_value!("to_ne_bytes", NONE, ReturnKind::ByteArray, N::ToNeBytes),
    uint_value!("to_ne_bytes", NONE, ReturnKind::ByteArray, N::ToNeBytes),
    int_value!(
        "from_le_bytes",
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        N::FromLeBytes
    ),
    uint_value!(
        "from_le_bytes",
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        N::FromLeBytes
    ),
    int_value!(
        "from_ne_bytes",
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        N::FromNeBytes
    ),
    uint_value!(
        "from_ne_bytes",
        BYTE_ARRAY_ONE,
        ReturnKind::Same,
        N::FromNeBytes
    ),
    uint_value!(
        "wrapping_add_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::AddSigned)
    ),
    uint_value!(
        "wrapping_sub_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::SubSigned)
    ),
    int_value!(
        "wrapping_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Div)
    ),
    uint_value!(
        "wrapping_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Div)
    ),
    int_value!(
        "wrapping_div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::DivEuclid)
    ),
    uint_value!(
        "wrapping_div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::DivEuclid)
    ),
    int_value!(
        "wrapping_rem",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Rem)
    ),
    uint_value!(
        "wrapping_rem",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Rem)
    ),
    int_value!(
        "wrapping_rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::RemEuclid)
    ),
    uint_value!(
        "wrapping_rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::RemEuclid)
    ),
    int_value!(
        "wrapping_neg",
        NONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Neg)
    ),
    uint_value!(
        "wrapping_neg",
        NONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Neg)
    ),
    int_value!(
        "wrapping_shl",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Shl)
    ),
    uint_value!(
        "wrapping_shl",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Shl)
    ),
    int_value!(
        "wrapping_shr",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Shr)
    ),
    uint_value!(
        "wrapping_shr",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Shr)
    ),
    int_value!(
        "wrapping_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Pow)
    ),
    uint_value!(
        "wrapping_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Wrapping, A::Pow)
    ),
    uint_value!(
        "saturating_add_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::AddSigned)
    ),
    uint_value!(
        "saturating_sub_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::SubSigned)
    ),
    int_value!(
        "saturating_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::Div)
    ),
    uint_value!(
        "saturating_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::Div)
    ),
    int_value!(
        "saturating_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::Pow)
    ),
    uint_value!(
        "saturating_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Saturating, A::Pow)
    ),
    uint_value!(
        "overflowing_add_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::AddSigned)
    ),
    int_value!(
        "overflowing_sub",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Sub)
    ),
    uint_value!(
        "overflowing_sub",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Sub)
    ),
    uint_value!(
        "overflowing_sub_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::SubSigned)
    ),
    int_value!(
        "overflowing_mul",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Mul)
    ),
    uint_value!(
        "overflowing_mul",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Mul)
    ),
    int_value!(
        "overflowing_div",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Div)
    ),
    uint_value!(
        "overflowing_div",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Div)
    ),
    int_value!(
        "overflowing_div_euclid",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::DivEuclid)
    ),
    uint_value!(
        "overflowing_div_euclid",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::DivEuclid)
    ),
    int_value!(
        "overflowing_rem",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Rem)
    ),
    uint_value!(
        "overflowing_rem",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Rem)
    ),
    int_value!(
        "overflowing_rem_euclid",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::RemEuclid)
    ),
    uint_value!(
        "overflowing_rem_euclid",
        SELF_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::RemEuclid)
    ),
    int_value!(
        "overflowing_neg",
        NONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Neg)
    ),
    uint_value!(
        "overflowing_neg",
        NONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Neg)
    ),
    int_value!(
        "overflowing_shl",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Shl)
    ),
    uint_value!(
        "overflowing_shl",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Shl)
    ),
    int_value!(
        "overflowing_shr",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Shr)
    ),
    uint_value!(
        "overflowing_shr",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Shr)
    ),
    int_value!(
        "overflowing_pow",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Pow)
    ),
    uint_value!(
        "overflowing_pow",
        U32_ONE,
        ReturnKind::Tuple(OVERFLOWING),
        N::Arithmetic(M::Overflowing, A::Pow)
    ),
    uint_value!(
        "carrying_add",
        SELF_BOOL,
        ReturnKind::Tuple(OVERFLOWING),
        N::CarryingAdd
    ),
    uint_value!(
        "borrowing_sub",
        SELF_BOOL,
        ReturnKind::Tuple(OVERFLOWING),
        N::BorrowingSub
    ),
    uint_value!(
        "carrying_mul",
        SELF_TWO,
        ReturnKind::Tuple(WIDE_PAIR),
        N::CarryingMul
    ),
    uint_value!(
        "carrying_mul_add",
        SELF_THREE,
        ReturnKind::Tuple(WIDE_PAIR),
        N::CarryingMulAdd
    ),
    int_value!(
        "strict_add",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Add)
    ),
    uint_value!(
        "strict_add",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Add)
    ),
    uint_value!(
        "strict_add_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::AddSigned)
    ),
    int_value!(
        "strict_sub",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Sub)
    ),
    uint_value!(
        "strict_sub",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Sub)
    ),
    uint_value!(
        "strict_sub_signed",
        &[crate::signature::ParamKind::SignedSame],
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::SubSigned)
    ),
    int_value!(
        "strict_mul",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Mul)
    ),
    uint_value!(
        "strict_mul",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Mul)
    ),
    int_value!(
        "strict_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Div)
    ),
    uint_value!(
        "strict_div",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Div)
    ),
    int_value!(
        "strict_div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::DivEuclid)
    ),
    uint_value!(
        "strict_div_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::DivEuclid)
    ),
    int_value!(
        "strict_rem",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Rem)
    ),
    uint_value!(
        "strict_rem",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Rem)
    ),
    int_value!(
        "strict_rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::RemEuclid)
    ),
    uint_value!(
        "strict_rem_euclid",
        SELF_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::RemEuclid)
    ),
    int_value!(
        "strict_neg",
        NONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Neg)
    ),
    uint_value!(
        "strict_neg",
        NONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Neg)
    ),
    int_value!(
        "strict_shl",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Shl)
    ),
    uint_value!(
        "strict_shl",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Shl)
    ),
    int_value!(
        "strict_shr",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Shr)
    ),
    uint_value!(
        "strict_shr",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Shr)
    ),
    int_value!(
        "strict_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Pow)
    ),
    uint_value!(
        "strict_pow",
        U32_ONE,
        ReturnKind::Same,
        N::Arithmetic(M::Strict, A::Pow)
    ),
    unchecked_int!(
        "unchecked_add",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Add)
    ),
    unchecked_uint!(
        "unchecked_add",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Add)
    ),
    unchecked_int!(
        "unchecked_sub",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Sub)
    ),
    unchecked_uint!(
        "unchecked_sub",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Sub)
    ),
    unchecked_int!(
        "unchecked_mul",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Mul)
    ),
    unchecked_uint!(
        "unchecked_mul",
        SELF_ONE,
        N::Arithmetic(M::Unchecked, A::Mul)
    ),
    unsafe_method(
        MethodOwner::Int,
        "unchecked_shl",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntNumeric(N::Arithmetic(M::Unchecked, A::Shl)),
    ),
    unsafe_method(
        MethodOwner::Uint,
        "unchecked_shl",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntNumeric(N::Arithmetic(M::Unchecked, A::Shl)),
    ),
    unsafe_method(
        MethodOwner::Int,
        "unchecked_shr",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntNumeric(N::Arithmetic(M::Unchecked, A::Shr)),
    ),
    unsafe_method(
        MethodOwner::Uint,
        "unchecked_shr",
        ReceiverMode::Value,
        U32_ONE,
        ReturnKind::Same,
        IntrinsicOp::IntNumeric(N::Arithmetic(M::Unchecked, A::Shr)),
    ),
    int_value!("ilog", SELF_ONE, ReturnKind::U32, N::Ilog),
    uint_value!("ilog", SELF_ONE, ReturnKind::U32, N::Ilog),
    int_value!("ilog2", NONE, ReturnKind::U32, N::Ilog2),
    uint_value!("ilog2", NONE, ReturnKind::U32, N::Ilog2),
    int_value!("ilog10", NONE, ReturnKind::U32, N::Ilog10),
    uint_value!("ilog10", NONE, ReturnKind::U32, N::Ilog10),
];
