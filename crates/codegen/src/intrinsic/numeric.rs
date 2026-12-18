//! Code generation for the extended integer, bit, byte-order, and ASCII methods.

use inkwell::IntPredicate;
use inkwell::types::IntType;
use inkwell::values::{BasicValueEnum, IntValue};
use seal_methods::{IntNumericOp, MethodOwner};
use seal_mir::Operand;
use seal_span::Span;

use crate::error::CodegenError;
use crate::function::FunctionLowerer;

use super::int_value_ext::IntValueExt;

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Emits one extended integer numeric operation.
    pub(crate) fn int_numeric_intrinsic(
        &self,
        owner: MethodOwner,
        op: IntNumericOp,
        value: IntValue<'ctx>,
        args: &[Operand],
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let signed = owner == MethodOwner::Int;
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        match op {
            IntNumericOp::Arithmetic(mode, arithmetic) => {
                self.int_arithmetic_numeric(mode, arithmetic, value, args, signed, span)
            }
            IntNumericOp::AbsDiff => {
                let rhs = self.load_operand(&args[0])?.into_int_value();
                let greater = self.int_compare(
                    if signed {
                        IntPredicate::SGE
                    } else {
                        IntPredicate::UGE
                    },
                    value,
                    rhs,
                )?;
                let first = self.build(
                    self.builder.build_int_sub(value, rhs, "abs diff"),
                    "abs diff",
                )?;
                let second = self.build(
                    self.builder.build_int_sub(rhs, value, "abs diff"),
                    "abs diff",
                )?;
                Ok(self.build(
                    self.builder
                        .build_select(greater, first, second, "abs diff"),
                    "abs diff select",
                )?)
            }
            IntNumericOp::Midpoint => {
                let rhs = self.load_operand(&args[0])?.into_int_value();
                let both = self.build(
                    self.builder.build_and(value, rhs, "midpoint and"),
                    "midpoint",
                )?;
                let either = self.build(
                    self.builder.build_xor(value, rhs, "midpoint xor"),
                    "midpoint",
                )?;
                let shifted = self.build(
                    self.builder.build_right_shift(
                        either,
                        int_ty.const_int(1, false),
                        signed,
                        "midpoint shift",
                    ),
                    "midpoint shift",
                )?;
                Ok(self
                    .build(
                        self.builder.build_int_add(both, shifted, "midpoint"),
                        "midpoint add",
                    )?
                    .into())
            }
            IntNumericOp::DivCeil => self.int_div_ceil(value, &args[0], signed, span),
            IntNumericOp::NextMultipleOf => self.int_next_multiple(value, &args[0], signed, span),
            IntNumericOp::IsMultipleOf => self.int_is_multiple(value, &args[0], signed),
            IntNumericOp::NextPowerOfTwo => self.int_next_power_of_two(value),
            IntNumericOp::IsPowerOfTwo => self.int_is_power_of_two(value),
            IntNumericOp::Isqrt => self.int_isqrt(value, signed, span),
            IntNumericOp::Ilog | IntNumericOp::Ilog2 | IntNumericOp::Ilog10 => {
                self.int_ilog(op, value, args, signed, span)
            }
            IntNumericOp::CountZeros => {
                let ones = self.int_unary_intrinsic("ctpop", value)?.into_int_value();
                let count = self.int_sub_const(self.int_const(int_ty, u128::from(width)), ones)?;
                self.resize_to_u32(count)
            }
            IntNumericOp::LeadingOnes => {
                let inverted = self.build(
                    self.builder.build_not(value, "leading ones"),
                    "leading ones",
                )?;
                let count = self
                    .int_leading_trailing_zeros("ctlz", inverted.into_int_value())?
                    .into_int_value();
                self.resize_to_u32(count)
            }
            IntNumericOp::TrailingOnes => {
                let inverted = self.build(
                    self.builder.build_not(value, "trailing ones"),
                    "trailing ones",
                )?;
                let count = self
                    .int_leading_trailing_zeros("cttz", inverted.into_int_value())?
                    .into_int_value();
                self.resize_to_u32(count)
            }
            IntNumericOp::BitWidth => {
                let zero = int_ty.const_zero();
                let is_zero = self.int_compare(IntPredicate::EQ, value, zero)?;
                let zeros = self
                    .int_leading_trailing_zeros("ctlz", value)?
                    .into_int_value();
                let width_value = self.int_const(int_ty, u128::from(width));
                let bits = self.build(
                    self.builder.build_int_sub(width_value, zeros, "bit width"),
                    "bit width",
                )?;
                let result = self.build(
                    self.builder
                        .build_select(is_zero, zero, bits, "bit width select"),
                    "bit width select",
                )?;
                self.resize_to_u32(result.into_int_value())
            }
            IntNumericOp::IsolateHighestOne => {
                let zero = int_ty.const_zero();
                let is_zero = self.int_compare(IntPredicate::EQ, value, zero)?;
                let zeros = self
                    .int_leading_trailing_zeros("ctlz", value)?
                    .into_int_value();
                let last =
                    self.int_sub_const(self.int_const(int_ty, u128::from(width - 1)), zeros)?;
                let one = self.int_const(int_ty, 1);
                let shift = self.resize_int(last, int_ty)?;
                let bit = self.build(
                    self.builder.build_left_shift(one, shift, "isolate highest"),
                    "isolate highest",
                )?;
                Ok(self.build(
                    self.builder
                        .build_select(is_zero, zero, bit, "isolate select"),
                    "isolate select",
                )?)
            }
            IntNumericOp::IsolateLowestOne => {
                let negated = self.build(
                    self.builder
                        .build_int_sub(int_ty.const_zero(), value, "lowest neg"),
                    "lowest neg",
                )?;
                Ok(self
                    .build(
                        self.builder
                            .build_and(value, negated.into_int_value(), "isolate lowest"),
                        "isolate lowest",
                    )?
                    .into())
            }
            IntNumericOp::ReverseBits => {
                if width <= 8 {
                    if width == 8 {
                        let function = self.intrinsic_function(
                            "llvm.bitreverse.i8",
                            &[int_ty.into()],
                            int_ty.into(),
                        )?;
                        return self.call_intrinsic(function, &[value.into()]);
                    }
                    return Ok(value.into());
                }
                let function = self.intrinsic_function(
                    &format!("llvm.bitreverse.i{width}"),
                    &[int_ty.into()],
                    int_ty.into(),
                )?;
                self.call_intrinsic(function, &[value.into()])
            }
            IntNumericOp::UnboundedShl | IntNumericOp::UnboundedShr => {
                self.int_unbounded_shift(op == IntNumericOp::UnboundedShl, value, &args[0], signed)
            }
            IntNumericOp::ToBe
            | IntNumericOp::FromBe
            | IntNumericOp::ToLe
            | IntNumericOp::FromLe => {
                if matches!(op, IntNumericOp::ToLe | IntNumericOp::FromLe) || width <= 8 {
                    return Ok(value.into());
                }
                let function = self.intrinsic_function(
                    &format!("llvm.bswap.i{width}"),
                    &[int_ty.into()],
                    int_ty.into(),
                )?;
                self.call_intrinsic(function, &[value.into()])
            }
            IntNumericOp::ToLeBytes | IntNumericOp::ToNeBytes => self.int_to_le_bytes(value),
            IntNumericOp::FromLeBytes | IntNumericOp::FromNeBytes => {
                self.int_from_le_bytes(&args[0])
            }
            IntNumericOp::CarryingAdd | IntNumericOp::BorrowingSub => {
                self.int_carry_borrow(op == IntNumericOp::CarryingAdd, value, args)
            }
            IntNumericOp::CarryingMul | IntNumericOp::CarryingMulAdd => {
                self.int_carrying_mul(op == IntNumericOp::CarryingMulAdd, value, args)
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
            | IntNumericOp::IsAsciiControl => self.int_ascii(op, value, args).map(Into::into),
        }
    }

    fn int_ascii(
        &self,
        op: IntNumericOp,
        value: IntValue<'ctx>,
        args: &[Operand],
    ) -> Result<IntValue<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let range = |low: u64, high: u64| -> Result<IntValue<'ctx>, CodegenError> {
            let low = int_ty.const_int(low, false);
            let high = int_ty.const_int(high, false);
            let above = self.int_compare(IntPredicate::UGE, value, low)?;
            let below = self.int_compare(IntPredicate::ULE, value, high)?;
            self.build(
                self.builder.build_and(above, below, "ascii range"),
                "ascii range",
            )
        };
        let alpha = |byte: IntValue<'ctx>| -> Result<IntValue<'ctx>, CodegenError> {
            let upper = self.ascii_between(byte, u64::from(b'A'), u64::from(b'Z'))?;
            let lower = self.ascii_between(byte, u64::from(b'a'), u64::from(b'z'))?;
            self.build(
                self.builder.build_or(upper, lower, "ascii alpha"),
                "ascii alpha",
            )
        };
        match op {
            IntNumericOp::IsAscii => {
                self.int_compare(IntPredicate::ULE, value, int_ty.const_int(0x7f, false))
            }
            IntNumericOp::AsciiToUpper => {
                let lower = range(u64::from(b'a'), u64::from(b'z'))?;
                let adjusted = self.build(
                    self.builder
                        .build_int_sub(value, int_ty.const_int(32, false), "ascii upper"),
                    "ascii upper",
                )?;
                let result = self.build(
                    self.builder
                        .build_select(lower, adjusted, value, "ascii upper select"),
                    "ascii upper select",
                )?;
                Ok(result.into_int_value())
            }
            IntNumericOp::AsciiToLower => {
                let upper = range(u64::from(b'A'), u64::from(b'Z'))?;
                let adjusted = self.build(
                    self.builder
                        .build_int_add(value, int_ty.const_int(32, false), "ascii lower"),
                    "ascii lower",
                )?;
                let result = self.build(
                    self.builder
                        .build_select(upper, adjusted, value, "ascii lower select"),
                    "ascii lower select",
                )?;
                Ok(result.into_int_value())
            }
            IntNumericOp::EqIgnoreAsciiCase => {
                let other = self.load_operand(&args[0])?.into_int_value();
                let left_lower = self.ascii_lower(value)?;
                let right_lower = self.ascii_lower(other)?;
                self.int_compare(IntPredicate::EQ, left_lower, right_lower)
            }
            IntNumericOp::IsAsciiAlphabetic => alpha(value),
            IntNumericOp::IsAsciiLowercase => range(u64::from(b'a'), u64::from(b'z')),
            IntNumericOp::IsAsciiAlphanumeric => {
                let letter = alpha(value)?;
                let digit = self.ascii_between(value, u64::from(b'0'), u64::from(b'9'))?;
                self.build(
                    self.builder.build_or(letter, digit, "ascii alnum"),
                    "ascii alnum",
                )
            }
            IntNumericOp::IsAsciiDigit => range(u64::from(b'0'), u64::from(b'9')),
            IntNumericOp::IsAsciiHexdigit => {
                let digit = range(u64::from(b'0'), u64::from(b'9'))?;
                let upper = range(u64::from(b'A'), u64::from(b'F'))?;
                let lower = range(u64::from(b'a'), u64::from(b'f'))?;
                let combined = self.build(
                    self.builder.build_or(upper, lower, "hex cased"),
                    "hex cased",
                )?;
                self.build(
                    self.builder
                        .build_or(digit, combined.into_int_value(), "hex digit"),
                    "hex digit",
                )
            }
            IntNumericOp::IsAsciiGraphic => range(0x21, 0x7e),
            IntNumericOp::IsAsciiPunctuation => {
                let first = range(0x21, 0x2f)?;
                let second = range(0x3a, 0x40)?;
                let third = range(0x5b, 0x60)?;
                let fourth = range(0x7b, 0x7e)?;
                let one = self.build(
                    self.builder.build_or(first, second, "punctuation"),
                    "punctuation",
                )?;
                let two = self.build(
                    self.builder.build_or(third, fourth, "punctuation"),
                    "punctuation",
                )?;
                self.build(
                    self.builder.build_or(
                        one.into_int_value(),
                        two.into_int_value(),
                        "punctuation",
                    ),
                    "punctuation",
                )
            }
            IntNumericOp::IsAsciiWhitespace => {
                let mut flags = Vec::new();
                for byte in [b' ', b'\t', b'\n', 0x0b, 0x0c, b'\r'] {
                    flags.push(self.int_compare(
                        IntPredicate::EQ,
                        value,
                        int_ty.const_int(u64::from(byte), false),
                    )?);
                }
                let mut combined = flags[0];
                for flag in &flags[1..] {
                    combined = self.build(
                        self.builder.build_or(combined, *flag, "whitespace"),
                        "whitespace",
                    )?;
                }
                Ok(combined)
            }
            IntNumericOp::IsAsciiControl => {
                let low =
                    self.int_compare(IntPredicate::ULE, value, int_ty.const_int(0x1f, false))?;
                let del =
                    self.int_compare(IntPredicate::EQ, value, int_ty.const_int(0x7f, false))?;
                Ok(self.build(self.builder.build_or(low, del, "control"), "control")?)
            }
            _ => Err(CodegenError::internal("unexpected ASCII operation")),
        }
    }

    fn ascii_between(
        &self,
        value: IntValue<'ctx>,
        low: u64,
        high: u64,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let above = self.int_compare(IntPredicate::UGE, value, int_ty.const_int(low, false))?;
        let below = self.int_compare(IntPredicate::ULE, value, int_ty.const_int(high, false))?;
        self.build(
            self.builder.build_and(above, below, "ascii range"),
            "ascii range",
        )
    }

    fn ascii_lower(&self, value: IntValue<'ctx>) -> Result<IntValue<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let upper = self.ascii_between(value, u64::from(b'A'), u64::from(b'Z'))?;
        let adjusted = self.build(
            self.builder
                .build_int_add(value, int_ty.const_int(32, false), "ascii lower"),
            "ascii lower",
        )?;
        let result = self.build(
            self.builder
                .build_select(upper, adjusted, value, "ascii lower select"),
            "ascii lower select",
        )?;
        Ok(result.into_int_value())
    }

    pub(crate) fn resize_to_u32(
        &self,
        value: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let i32_ty = self.i32_type()?;
        let resized = self.resize_int(value, i32_ty)?;
        Ok(resized.into())
    }

    pub(crate) fn int_const(&self, int_ty: IntType<'ctx>, value: u128) -> IntValue<'ctx> {
        let width = int_ty.get_bit_width();
        if width > 64 {
            let low = value as u64;
            let high = (value >> 64) as u64;
            int_ty.const_int_arbitrary_precision(&[low, high])
        } else {
            let masked = if width >= 64 {
                value as u64
            } else {
                value as u64 & ((1u64 << width) - 1)
            };
            int_ty.const_int(masked, false)
        }
    }

    pub(crate) fn int_sub_const(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        self.build(self.builder.build_int_sub(lhs, rhs, "sub"), "sub")
    }

    pub(crate) fn int_compare(
        &self,
        predicate: IntPredicate,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        self.build(
            self.builder
                .build_int_compare(predicate, lhs, rhs, "compare"),
            "compare",
        )
    }
}
