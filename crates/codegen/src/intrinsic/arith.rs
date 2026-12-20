//! Arithmetic, shift, and helper lowering for extended integer methods.

use inkwell::IntPredicate;
use inkwell::values::{BasicValueEnum, IntValue};
use seal_methods::{
    INT_DIVISION_BY_ZERO, INT_INVALID_LOG_BASE, INT_INVALID_SHIFT, INT_NEGATIVE_SQRT,
    INT_NON_POSITIVE_LOG, INT_OVERFLOW, IntArithmeticOp, IntNumericMode, IntNumericOp,
};
use seal_mir::Operand;
use seal_span::Span;

use crate::error::CodegenError;
use crate::function::FunctionLowerer;

use super::int_value_ext::IntValueExt;

struct ModeResult<'ctx> {
    mode: IntNumericMode,
    result: IntValue<'ctx>,
    overflow: IntValue<'ctx>,
    signed: bool,
    lhs: IntValue<'ctx>,
    rhs: Option<IntValue<'ctx>>,
    arithmetic: IntArithmeticOp,
    span: Span,
}

struct DivisionResult<'ctx> {
    mode: IntNumericMode,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
    signed: bool,
    euclid: bool,
    want_rem: bool,
    span: Span,
}

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    pub(crate) fn int_arithmetic_numeric(
        &self,
        mode: IntNumericMode,
        arithmetic: IntArithmeticOp,
        value: IntValue<'ctx>,
        args: &[Operand],
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        match arithmetic {
            IntArithmeticOp::Div
            | IntArithmeticOp::DivEuclid
            | IntArithmeticOp::Rem
            | IntArithmeticOp::RemEuclid => {
                let rhs = self.load_operand(&args[0])?.into_int_value();
                let euclid = matches!(
                    arithmetic,
                    IntArithmeticOp::DivEuclid | IntArithmeticOp::RemEuclid
                );
                let want_rem = matches!(
                    arithmetic,
                    IntArithmeticOp::Rem | IntArithmeticOp::RemEuclid
                );
                self.int_division_numeric(DivisionResult {
                    mode,
                    lhs: value,
                    rhs,
                    signed,
                    euclid,
                    want_rem,
                    span,
                })
            }
            IntArithmeticOp::Neg => {
                let result = self.build(
                    self.builder
                        .build_int_sub(int_ty.const_zero(), value, "neg"),
                    "neg",
                )?;
                let zero = int_ty.const_zero();
                let minimum = self.int_const(int_ty, 1u128 << (int_ty.get_bit_width() - 1));
                let signed_overflow = self.int_compare(IntPredicate::EQ, value, minimum)?;
                let unsigned_overflow = self.int_compare(IntPredicate::NE, value, zero)?;
                let overflow = if signed {
                    signed_overflow
                } else {
                    unsigned_overflow
                };
                self.int_mode_result(ModeResult {
                    mode,
                    result,
                    overflow,
                    signed,
                    lhs: value,
                    rhs: None,
                    arithmetic,
                    span,
                })
            }
            IntArithmeticOp::Shl | IntArithmeticOp::Shr => {
                let left = arithmetic == IntArithmeticOp::Shl;
                self.int_shift_numeric(mode, value, &args[0], signed, left, span)
            }
            IntArithmeticOp::Pow => {
                let exponent = self.load_operand(&args[0])?.into_int_value();
                self.int_pow_numeric(mode, value, exponent, signed, span)
            }
            _ => {
                let rhs = self.load_operand(&args[0])?.into_int_value();
                let signed_rhs = matches!(
                    arithmetic,
                    IntArithmeticOp::AddSigned | IntArithmeticOp::SubSigned
                );
                let subtract = matches!(
                    arithmetic,
                    IntArithmeticOp::Sub | IntArithmeticOp::SubSigned
                );
                let multiply = arithmetic == IntArithmeticOp::Mul;
                let (result, overflow) = if signed {
                    self.int_overflow_binary(signed, multiply, subtract, value, rhs)?
                } else if signed_rhs {
                    let zero = int_ty.const_zero();
                    let rhs_negative = self.int_compare(IntPredicate::SLT, rhs, zero)?;
                    let result = if subtract {
                        self.build(
                            self.builder.build_int_sub(value, rhs, "signed op"),
                            "signed op",
                        )?
                    } else {
                        self.build(
                            self.builder.build_int_add(value, rhs, "signed op"),
                            "signed op",
                        )?
                    };
                    let less =
                        self.int_compare(IntPredicate::ULT, result.into_int_value(), value)?;
                    let greater =
                        self.int_compare(IntPredicate::UGT, result.into_int_value(), value)?;
                    let positive_overflow = if subtract { greater } else { less };
                    let negative_overflow = if subtract { less } else { greater };
                    let overflow = self.build(
                        self.builder.build_select(
                            rhs_negative,
                            negative_overflow,
                            positive_overflow,
                            "signed overflow",
                        ),
                        "signed overflow",
                    )?;
                    (result, overflow.into_int_value())
                } else {
                    self.int_overflow_binary(false, multiply, subtract, value, rhs)?
                };
                self.int_mode_result(ModeResult {
                    mode,
                    result,
                    overflow,
                    signed,
                    lhs: value,
                    rhs: Some(rhs),
                    arithmetic,
                    span,
                })
            }
        }
    }

    fn int_mode_result(
        &self,
        call: ModeResult<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ModeResult {
            mode,
            result,
            overflow,
            signed,
            lhs,
            rhs,
            arithmetic,
            span,
        } = call;
        let int_ty = lhs.get_type();
        let width = int_ty.get_bit_width();
        match mode {
            IntNumericMode::Wrapping => Ok(result.into()),
            IntNumericMode::Overflowing => self.overflow_pair(result, overflow),
            IntNumericMode::Strict => {
                let not_overflow = self.build(
                    self.builder.build_not(overflow, "strict check"),
                    "strict check",
                )?;
                self.check_or_panic(not_overflow.into_int_value(), span, INT_OVERFLOW)?;
                Ok(result.into())
            }
            IntNumericMode::Unchecked => Ok(result.into()),
            IntNumericMode::Saturating => {
                let minimum_bits = 1u128 << (width - 1);
                let maximum_bits = minimum_bits - 1;
                let unsigned_max = if width >= 128 {
                    u128::MAX
                } else {
                    (1u128 << width) - 1
                };
                let limit = if !signed
                    && matches!(
                        arithmetic,
                        IntArithmeticOp::AddSigned | IntArithmeticOp::SubSigned
                    ) {
                    let rhs = rhs.ok_or_else(|| {
                        CodegenError::internal("saturating signed operation without rhs")
                    })?;
                    let rhs_negative =
                        self.int_compare(IntPredicate::SLT, rhs, int_ty.const_zero())?;
                    let go_low = if arithmetic == IntArithmeticOp::AddSigned {
                        rhs_negative
                    } else {
                        self.build(
                            self.builder.build_not(rhs_negative, "saturate low"),
                            "saturate low",
                        )?
                        .into_int_value()
                    };
                    let selected = self.build(
                        self.builder.build_select(
                            go_low,
                            int_ty.const_zero(),
                            self.int_const(int_ty, unsigned_max),
                            "saturate limit",
                        ),
                        "saturate limit",
                    )?;
                    selected.into_int_value()
                } else if !signed {
                    if arithmetic == IntArithmeticOp::Sub {
                        int_ty.const_zero()
                    } else {
                        self.int_const(int_ty, unsigned_max)
                    }
                } else {
                    let (min, max) = (
                        self.int_const(int_ty, minimum_bits),
                        self.int_const(int_ty, maximum_bits),
                    );
                    let zero = int_ty.const_zero();
                    let negative_rhs =
                        rhs.map(|rhs| self.int_compare(IntPredicate::SLT, rhs, zero));
                    let negative_result = self.int_compare(IntPredicate::SLT, lhs, zero)?;
                    let go_low = match arithmetic {
                        IntArithmeticOp::Add | IntArithmeticOp::AddSigned => match negative_rhs {
                            Some(Ok(flag)) => flag,
                            Some(Err(error)) => return Err(error),
                            None => negative_result,
                        },
                        IntArithmeticOp::Sub | IntArithmeticOp::SubSigned => match negative_rhs {
                            Some(Ok(flag)) => self
                                .build(
                                    self.builder.build_not(flag, "sub saturate"),
                                    "sub saturate",
                                )?
                                .into_int_value(),
                            Some(Err(error)) => return Err(error),
                            None => self
                                .build(
                                    self.builder.build_not(negative_result, "sub saturate"),
                                    "sub saturate",
                                )?
                                .into_int_value(),
                        },
                        IntArithmeticOp::Mul => {
                            let rhs = rhs.ok_or_else(|| {
                                CodegenError::internal("saturating mul without rhs")
                            })?;
                            let same = self.int_compare(IntPredicate::SLT, rhs, zero)?;
                            let lhs_negative = negative_result;
                            self.build(
                                self.builder.build_xor(lhs_negative, same, "mul signs"),
                                "mul signs",
                            )?
                            .into_int_value()
                        }
                        _ => negative_result,
                    };
                    let selected = self.build(
                        self.builder
                            .build_select(go_low, min, max, "saturate limit"),
                        "saturate limit",
                    )?;
                    selected.into_int_value()
                };
                let saturated = self.build(
                    self.builder
                        .build_select(overflow, limit, result, "saturate"),
                    "saturate",
                )?;
                Ok(saturated)
            }
        }
    }

    fn int_overflow_binary(
        &self,
        signed: bool,
        multiply: bool,
        subtract: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
        let int_ty = lhs.get_type();
        let name = if multiply {
            "mul"
        } else if subtract {
            "sub"
        } else {
            "add"
        };
        let prefix = if signed { "s" } else { "u" };
        let bool_ty = self.context.bool_type();
        let pair_ty = self
            .context
            .struct_type(&[int_ty.into(), bool_ty.into()], false);
        let function = self.intrinsic_function(
            &format!(
                "llvm.{prefix}{name}.with.overflow.i{}",
                int_ty.get_bit_width()
            ),
            &[int_ty.into(), int_ty.into()],
            pair_ty.into(),
        )?;
        let pair = self
            .call_intrinsic(function, &[lhs.into(), rhs.into()])?
            .into_struct_value();
        let value = self
            .build(
                self.builder.build_extract_value(pair, 0, "overflow value"),
                "overflow value",
            )?
            .into_int_value();
        let overflow = self
            .build(
                self.builder.build_extract_value(pair, 1, "overflow flag"),
                "overflow flag",
            )?
            .into_int_value();
        Ok((value, overflow))
    }

    fn overflow_pair(
        &self,
        value: IntValue<'ctx>,
        overflow: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let bool_ty = self.context.bool_type();
        let pair_ty = self
            .context
            .struct_type(&[int_ty.into(), bool_ty.into()], false);
        let mut pair = pair_ty.get_undef();
        pair = self
            .build(
                self.builder
                    .build_insert_value(pair, value, 0, "pair value"),
                "pair insert",
            )?
            .into_struct_value();
        pair = self
            .build(
                self.builder
                    .build_insert_value(pair, overflow, 1, "pair overflow"),
                "pair insert",
            )?
            .into_struct_value();
        Ok(pair.into())
    }

    fn int_shift_numeric(
        &self,
        mode: IntNumericMode,
        value: IntValue<'ctx>,
        amount_operand: &Operand,
        signed: bool,
        left: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let i32_ty = self.i32_type()?;
        let amount = self.load_operand(amount_operand)?.into_int_value();
        let out_of_range = self.int_compare(
            IntPredicate::UGE,
            amount,
            i32_ty.const_int(u64::from(width), false),
        )?;
        let mask = i32_ty.const_int(u64::from(width - 1), false);
        let masked = self.build(
            self.builder.build_and(amount, mask, "shift mask"),
            "shift mask",
        )?;
        let shift_amount = self.resize_int(masked.into_int_value(), int_ty)?;
        let shifted = if left {
            self.build(
                self.builder.build_left_shift(value, shift_amount, "shift"),
                "shift",
            )?
        } else {
            self.build(
                self.builder
                    .build_right_shift(value, shift_amount, signed, "shift"),
                "shift",
            )?
        };
        match mode {
            IntNumericMode::Wrapping => Ok(shifted.into()),
            IntNumericMode::Overflowing => {
                self.overflow_pair(shifted.into_int_value(), out_of_range)
            }
            IntNumericMode::Strict => {
                let valid = self.build(
                    self.builder.build_not(out_of_range, "shift check"),
                    "shift check",
                )?;
                self.check_or_panic(valid.into_int_value(), span, INT_INVALID_SHIFT)?;
                Ok(shifted.into())
            }
            IntNumericMode::Unchecked => Ok(shifted.into()),
            IntNumericMode::Saturating => {
                let saturation = if left {
                    int_ty.const_zero()
                } else if signed {
                    let sign = self.build(
                        self.builder.build_right_shift(
                            value,
                            self.int_const(int_ty, u128::from(width - 1)),
                            true,
                            "shift sign",
                        ),
                        "shift sign",
                    )?;
                    sign.into_int_value()
                } else {
                    int_ty.const_zero()
                };
                let result = self.build(
                    self.builder
                        .build_select(out_of_range, saturation, shifted, "shift saturate"),
                    "shift saturate",
                )?;
                Ok(result.into_int_value().into())
            }
        }
    }

    fn int_pow_numeric(
        &self,
        mode: IntNumericMode,
        value: IntValue<'ctx>,
        exponent: IntValue<'ctx>,
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let bool_ty = self.context.bool_type();
        let preheader = self
            .builder
            .get_insert_block()
            .ok_or_else(|| CodegenError::internal("pow without insert block"))?;
        let header = self.context.append_basic_block(self.function, "pow.header");
        let body = self.context.append_basic_block(self.function, "pow.body");
        let done = self.context.append_basic_block(self.function, "pow.done");
        self.build(
            self.builder.build_unconditional_branch(header),
            "pow branch",
        )?;
        self.builder.position_at_end(header);
        let result_phi = self.build(self.builder.build_phi(int_ty, "pow result"), "pow phi")?;
        let factor_phi = self.build(self.builder.build_phi(int_ty, "pow factor"), "pow phi")?;
        let exp_phi = self.build(
            self.builder.build_phi(exponent.get_type(), "pow exp"),
            "pow phi",
        )?;
        let overflow_phi =
            self.build(self.builder.build_phi(bool_ty, "pow overflow"), "pow phi")?;
        result_phi.add_incoming(&[(&self.int_const(int_ty, 1), preheader)]);
        factor_phi.add_incoming(&[(&value, preheader)]);
        exp_phi.add_incoming(&[(&exponent, preheader)]);
        overflow_phi.add_incoming(&[(&bool_ty.const_zero(), preheader)]);
        let result_value = result_phi.as_basic_value().into_int_value();
        let factor_value = factor_phi.as_basic_value().into_int_value();
        let exp_value = exp_phi.as_basic_value().into_int_value();
        let overflow_value = overflow_phi.as_basic_value().into_int_value();
        let zero = exp_value.get_type().const_zero();
        let more = self.int_compare(IntPredicate::NE, exp_value, zero)?;
        self.build(
            self.builder.build_conditional_branch(more, body, done),
            "pow branch",
        )?;

        self.builder.position_at_end(body);
        let one = exp_value.get_type().const_int(1, false);
        let bit = self.build(self.builder.build_and(exp_value, one, "pow bit"), "pow bit")?;
        let bit_set = self.int_compare(IntPredicate::NE, bit.into_int_value(), zero)?;
        let (multiplied, mul_overflow) =
            self.int_overflow_binary(signed, true, false, result_value, factor_value)?;
        let new_result = self.build(
            self.builder
                .build_select(bit_set, multiplied, result_value, "pow result select"),
            "pow result select",
        )?;
        let (squared, square_overflow) =
            self.int_overflow_binary(signed, true, false, factor_value, factor_value)?;
        let next_exp = self.build(
            self.builder
                .build_right_shift(exp_value, one, false, "pow exp"),
            "pow exp",
        )?;
        let still_more = self.int_compare(IntPredicate::NE, next_exp.into_int_value(), zero)?;
        let result_overflow = self.build(
            self.builder
                .build_and(bit_set, mul_overflow, "pow overflow"),
            "pow overflow",
        )?;
        let square_used = self.build(
            self.builder
                .build_and(still_more, square_overflow, "pow overflow"),
            "pow overflow",
        )?;
        let combined = self.build(
            self.builder.build_or(
                overflow_value,
                self.build(
                    self.builder.build_or(
                        result_overflow.into_int_value(),
                        square_used.into_int_value(),
                        "pow overflow",
                    ),
                    "pow overflow",
                )?
                .into_int_value(),
                "pow overflow",
            ),
            "pow overflow",
        )?;
        self.build(self.builder.build_unconditional_branch(header), "pow latch")?;
        result_phi.add_incoming(&[(&new_result, body)]);
        factor_phi.add_incoming(&[(&squared, body)]);
        exp_phi.add_incoming(&[(&next_exp, body)]);
        overflow_phi.add_incoming(&[(&combined, body)]);

        self.builder.position_at_end(done);
        match mode {
            IntNumericMode::Wrapping | IntNumericMode::Unchecked => Ok(result_value.into()),
            IntNumericMode::Overflowing => self.overflow_pair(result_value, overflow_value),
            IntNumericMode::Strict => {
                let ok = self.build(
                    self.builder.build_not(overflow_value, "pow check"),
                    "pow check",
                )?;
                self.check_or_panic(ok.into_int_value(), span, INT_OVERFLOW)?;
                Ok(result_value.into())
            }
            IntNumericMode::Saturating => {
                let limit = if signed {
                    let minimum_bits = 1u128 << (width - 1);
                    let maximum_bits = minimum_bits - 1;
                    let negative_base =
                        self.int_compare(IntPredicate::SLT, value, int_ty.const_zero())?;
                    let odd = self.int_compare(
                        IntPredicate::NE,
                        self.build(
                            self.builder.build_and(
                                exponent,
                                exponent.get_type().const_int(1, false),
                                "pow parity",
                            ),
                            "pow parity",
                        )?
                        .into_int_value(),
                        exponent.get_type().const_zero(),
                    )?;
                    let negative = self.build(
                        self.builder.build_and(negative_base, odd, "pow negative"),
                        "pow negative",
                    )?;
                    let min = self.int_const(int_ty, minimum_bits);
                    let max = self.int_const(int_ty, maximum_bits);
                    self.build(
                        self.builder.build_select(negative, min, max, "pow limit"),
                        "pow limit",
                    )?
                    .into_int_value()
                } else {
                    let maximum = if width >= 128 {
                        u128::MAX
                    } else {
                        (1u128 << width) - 1
                    };
                    self.int_const(int_ty, maximum)
                };
                let saturated = self.build(
                    self.builder
                        .build_select(overflow_value, limit, result_value, "pow saturate"),
                    "pow saturate",
                )?;
                Ok(saturated)
            }
        }
    }

    fn int_safe_div_rem(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        signed: bool,
        span: Span,
    ) -> Result<(IntValue<'ctx>, IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
        let int_ty = lhs.get_type();
        let zero = int_ty.const_zero();
        let nonzero = self.int_compare(IntPredicate::NE, rhs, zero)?;
        self.check_or_panic(nonzero, span, INT_DIVISION_BY_ZERO)?;
        let mut divisor = rhs;
        let mut overflow = self.context.bool_type().const_zero();
        if signed {
            let minimum = self.int_const(int_ty, 1u128 << (int_ty.get_bit_width() - 1));
            let minus_one = self.int_const(int_ty, u128::MAX);
            let is_min = self.int_compare(IntPredicate::EQ, lhs, minimum)?;
            let is_minus_one = self.int_compare(IntPredicate::EQ, rhs, minus_one)?;
            overflow = self.build(
                self.builder.build_and(is_min, is_minus_one, "div overflow"),
                "div overflow",
            )?;
            divisor = self
                .build(
                    self.builder.build_select(
                        overflow,
                        self.int_const(int_ty, 1),
                        rhs,
                        "safe divisor",
                    ),
                    "safe divisor",
                )?
                .into_int_value();
        }
        let quotient = if signed {
            self.build(
                self.builder.build_int_signed_div(lhs, divisor, "quotient"),
                "quotient",
            )?
        } else {
            self.build(
                self.builder
                    .build_int_unsigned_div(lhs, divisor, "quotient"),
                "quotient",
            )?
        };
        let remainder = if signed {
            self.build(
                self.builder.build_int_signed_rem(lhs, divisor, "remainder"),
                "remainder",
            )?
        } else {
            self.build(
                self.builder
                    .build_int_unsigned_rem(lhs, divisor, "remainder"),
                "remainder",
            )?
        };
        let quotient = if signed {
            self.build(
                self.builder
                    .build_select(overflow, lhs, quotient, "safe quotient"),
                "safe quotient",
            )?
            .into_int_value()
        } else {
            quotient
        };
        let remainder = if signed {
            self.build(
                self.builder
                    .build_select(overflow, zero, remainder, "safe remainder"),
                "safe remainder",
            )?
            .into_int_value()
        } else {
            remainder
        };
        Ok((quotient, remainder, overflow))
    }

    fn int_division_numeric(
        &self,
        call: DivisionResult<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let DivisionResult {
            mode,
            lhs,
            rhs,
            signed,
            euclid,
            want_rem,
            span,
        } = call;
        let int_ty = lhs.get_type();
        let (mut quotient, mut remainder, overflow) =
            self.int_safe_div_rem(lhs, rhs, signed, span)?;
        if euclid && signed {
            let negative = self.int_compare(IntPredicate::SLT, remainder, int_ty.const_zero())?;
            let rhs_negative = self.int_compare(IntPredicate::SLT, rhs, int_ty.const_zero())?;
            let one = int_ty.const_int(1, false);
            let q_plus = self.build(
                self.builder.build_int_add(quotient, one, "euclid quotient"),
                "euclid quotient",
            )?;
            let q_minus = self.build(
                self.builder.build_int_sub(quotient, one, "euclid quotient"),
                "euclid quotient",
            )?;
            let q_negative_rhs = self
                .build(
                    self.builder
                        .build_select(rhs_negative, q_plus, q_minus, "euclid quotient"),
                    "euclid quotient",
                )?
                .into_int_value();
            quotient = self
                .build(
                    self.builder.build_select(
                        negative,
                        q_negative_rhs,
                        quotient,
                        "euclid quotient",
                    ),
                    "euclid quotient",
                )?
                .into_int_value();
            let r_plus = self.build(
                self.builder
                    .build_int_add(remainder, rhs, "euclid remainder"),
                "euclid remainder",
            )?;
            let r_minus = self.build(
                self.builder
                    .build_int_sub(remainder, rhs, "euclid remainder"),
                "euclid remainder",
            )?;
            let r_negative_rhs = self
                .build(
                    self.builder
                        .build_select(rhs_negative, r_minus, r_plus, "euclid remainder"),
                    "euclid remainder",
                )?
                .into_int_value();
            remainder = self
                .build(
                    self.builder.build_select(
                        negative,
                        r_negative_rhs,
                        remainder,
                        "euclid remainder",
                    ),
                    "euclid remainder",
                )?
                .into_int_value();
        }
        let result = if want_rem { remainder } else { quotient };
        let mode_result = match mode {
            IntNumericMode::Wrapping => result,
            IntNumericMode::Saturating => {
                if want_rem {
                    result
                } else {
                    let maximum =
                        self.int_const(int_ty, (1u128 << (int_ty.get_bit_width() - 1)) - 1);
                    self.build(
                        self.builder
                            .build_select(overflow, maximum, result, "div saturate"),
                        "div saturate",
                    )?
                    .into_int_value()
                }
            }
            IntNumericMode::Strict => {
                let ok = self.build(self.builder.build_not(overflow, "div check"), "div check")?;
                self.check_or_panic(ok.into_int_value(), span, INT_OVERFLOW)?;
                result
            }
            IntNumericMode::Unchecked => result,
            IntNumericMode::Overflowing => {
                return self.overflow_pair(result, overflow);
            }
        };
        Ok(mode_result.into())
    }

    pub(crate) fn int_div_ceil(
        &self,
        lhs: IntValue<'ctx>,
        rhs_operand: &Operand,
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let rhs = self.load_operand(rhs_operand)?.into_int_value();
        let int_ty = lhs.get_type();
        let (quotient, remainder, _overflow) = self.int_safe_div_rem(lhs, rhs, signed, span)?;
        let nonzero = self.int_compare(IntPredicate::NE, remainder, int_ty.const_zero())?;
        let adjust = if signed {
            let r_positive = self.int_compare(IntPredicate::SGT, remainder, int_ty.const_zero())?;
            let b_positive = self.int_compare(IntPredicate::SGT, rhs, int_ty.const_zero())?;
            let different = self.build(
                self.builder.build_xor(r_positive, b_positive, "ceil signs"),
                "ceil signs",
            )?;
            let same = self.build(
                self.builder
                    .build_not(different.into_int_value(), "ceil signs"),
                "ceil signs",
            )?;
            self.build(
                self.builder
                    .build_and(nonzero, same.into_int_value(), "ceil adjust"),
                "ceil adjust",
            )?
            .into_int_value()
        } else {
            nonzero
        };
        let incremented = self.build(
            self.builder
                .build_int_add(quotient, int_ty.const_int(1, false), "ceil"),
            "ceil",
        )?;
        let result = self.build(
            self.builder
                .build_select(adjust, incremented, quotient, "ceil select"),
            "ceil select",
        )?;
        Ok(result)
    }

    pub(crate) fn int_next_multiple(
        &self,
        lhs: IntValue<'ctx>,
        rhs_operand: &Operand,
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let rhs = self.load_operand(rhs_operand)?.into_int_value();
        let int_ty = lhs.get_type();
        let zero = int_ty.const_zero();
        let nonzero = self.int_compare(IntPredicate::NE, rhs, zero)?;
        self.check_or_panic(nonzero, span, INT_DIVISION_BY_ZERO)?;
        if !signed {
            let remainder = self.build(
                self.builder
                    .build_int_unsigned_rem(lhs, rhs, "multiple rem"),
                "multiple rem",
            )?;
            let has_remainder =
                self.int_compare(IntPredicate::NE, remainder.into_int_value(), zero)?;
            let delta = self.build(
                self.builder
                    .build_int_sub(rhs, remainder.into_int_value(), "multiple delta"),
                "multiple delta",
            )?;
            let next = self.build(
                self.builder
                    .build_int_add(lhs, delta.into_int_value(), "multiple next"),
                "multiple next",
            )?;
            return self.build(
                self.builder
                    .build_select(has_remainder, next, lhs, "multiple select"),
                "multiple select",
            );
        }
        // `srem` of MIN by -1 is undefined in LLVM. The divisor is replaced by
        // one only for the remainder, which is zero, so the exact result selects
        // `lhs` before the rounding adjustment runs.
        let minus_one = self.int_const(int_ty, u128::MAX);
        let is_minus_one = self.int_compare(IntPredicate::EQ, rhs, minus_one)?;
        let one = int_ty.const_int(1, false);
        let safe_rhs = self.build(
            self.builder
                .build_select(is_minus_one, one, rhs, "multiple divisor"),
            "multiple divisor",
        )?;
        let remainder = self.build(
            self.builder
                .build_int_signed_rem(lhs, safe_rhs.into_int_value(), "multiple rem"),
            "multiple rem",
        )?;
        let remainder = remainder.into_int_value();
        let exact = self.int_compare(IntPredicate::EQ, remainder, zero)?;
        let remainder_positive = self.int_compare(IntPredicate::SGT, remainder, zero)?;
        let rhs_negative = self.int_compare(IntPredicate::SLT, rhs, zero)?;

        let negative_remainder = self.build(
            self.builder
                .build_int_sub(zero, remainder, "multiple negative remainder"),
            "multiple negative remainder",
        )?;
        let positive_rhs_delta = self.build(
            self.builder.build_select(
                remainder_positive,
                self.build(
                    self.builder
                        .build_int_sub(rhs, remainder, "multiple positive delta"),
                    "multiple positive delta",
                )?,
                negative_remainder,
                "multiple delta",
            ),
            "multiple delta",
        )?;
        let positive_rhs_next = self.build(
            self.builder
                .build_int_add(lhs, positive_rhs_delta.into_int_value(), "multiple next"),
            "multiple next",
        )?;

        let negative_shift = self.build(
            self.builder
                .build_int_sub(remainder, rhs, "multiple negative shift"),
            "multiple negative shift",
        )?;
        let negative_rhs_shift = self.build(
            self.builder.build_select(
                remainder_positive,
                remainder,
                negative_shift,
                "multiple shift",
            ),
            "multiple shift",
        )?;
        let negative_rhs_next = self.build(
            self.builder
                .build_int_sub(lhs, negative_rhs_shift.into_int_value(), "multiple next"),
            "multiple next",
        )?;
        let rounded = self.build(
            self.builder.build_select(
                rhs_negative,
                negative_rhs_next,
                positive_rhs_next,
                "multiple rounded",
            ),
            "multiple rounded",
        )?;
        self.build(
            self.builder
                .build_select(exact, lhs, rounded.into_int_value(), "multiple select"),
            "multiple select",
        )
    }

    pub(crate) fn int_is_multiple(
        &self,
        lhs: IntValue<'ctx>,
        rhs_operand: &Operand,
        signed: bool,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let rhs = self.load_operand(rhs_operand)?.into_int_value();
        let int_ty = lhs.get_type();
        let zero = int_ty.const_zero();
        let divisor_zero = self.int_compare(IntPredicate::EQ, rhs, zero)?;
        let safe_rhs = self.build(
            self.builder.build_select(
                divisor_zero,
                int_ty.const_int(1, false),
                rhs,
                "multiple divisor",
            ),
            "multiple divisor",
        )?;
        let remainder = if signed {
            self.build(
                self.builder
                    .build_int_signed_rem(lhs, safe_rhs.into_int_value(), "multiple rem"),
                "multiple rem",
            )?
        } else {
            self.build(
                self.builder
                    .build_int_unsigned_rem(lhs, safe_rhs.into_int_value(), "multiple rem"),
                "multiple rem",
            )?
        };
        let divides = self.int_compare(IntPredicate::EQ, remainder.into_int_value(), zero)?;
        let zero_check = self.int_compare(IntPredicate::EQ, lhs, zero)?;
        self.build(
            self.builder
                .build_select(divisor_zero, zero_check, divides, "multiple"),
            "multiple",
        )
    }

    pub(crate) fn int_next_power_of_two(
        &self,
        value: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let zero = int_ty.const_zero();
        let one = int_ty.const_int(1, false);
        let le_one = self.int_compare(IntPredicate::ULE, value, one)?;
        let highest = self.int_const(int_ty, 1u128 << (width - 1));
        let too_large = self.int_compare(IntPredicate::UGT, value, highest)?;
        let mut smeared =
            self.build(self.builder.build_int_sub(value, one, "pow two"), "pow two")?;
        let mut shift = 1u32;
        while shift < width {
            let shifted = self.build(
                self.builder.build_right_shift(
                    smeared.into_int_value(),
                    self.int_const(int_ty, u128::from(shift)),
                    false,
                    "pow two shift",
                ),
                "pow two shift",
            )?;
            smeared = self.build(
                self.builder.build_or(
                    smeared.into_int_value(),
                    shifted.into_int_value(),
                    "pow two smear",
                ),
                "pow two smear",
            )?;
            shift *= 2;
        }
        let rounded = self.build(
            self.builder
                .build_int_add(smeared.into_int_value(), one, "pow two round"),
            "pow two round",
        )?;
        let result = self.build(
            self.builder
                .build_select(too_large, zero, rounded, "pow two select"),
            "pow two select",
        )?;
        self.build(
            self.builder.build_select(
                le_one,
                int_ty.const_int(1, false),
                result.into_int_value(),
                "pow two",
            ),
            "pow two",
        )
    }

    pub(crate) fn int_is_power_of_two(
        &self,
        value: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let zero = int_ty.const_zero();
        let one = int_ty.const_int(1, false);
        let nonzero = self.int_compare(IntPredicate::NE, value, zero)?;
        let less = self.build(
            self.builder.build_int_sub(value, one, "power two minus"),
            "power two minus",
        )?;
        let combined = self.build(
            self.builder
                .build_and(value, less.into_int_value(), "power two and"),
            "power two and",
        )?;
        let is_zero = self.int_compare(IntPredicate::EQ, combined.into_int_value(), zero)?;
        Ok(self
            .build(
                self.builder.build_and(nonzero, is_zero, "power two"),
                "power two",
            )?
            .into())
    }

    pub(crate) fn int_isqrt(
        &self,
        value: IntValue<'ctx>,
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        if signed {
            let nonnegative = self.int_compare(IntPredicate::SGE, value, int_ty.const_zero())?;
            self.check_or_panic(nonnegative, span, INT_NEGATIVE_SQRT)?;
        }
        let zero = int_ty.const_zero();
        let one = int_ty.const_int(1, false);
        let small = self.int_compare(IntPredicate::ULT, value, int_ty.const_int(2, false))?;
        let adjusted = self.build(
            self.builder.build_select(small, one, value, "sqrt input"),
            "sqrt input",
        )?;
        let preheader = self
            .builder
            .get_insert_block()
            .ok_or_else(|| CodegenError::internal("sqrt without block"))?;
        let header = self
            .context
            .append_basic_block(self.function, "sqrt.header");
        let body = self.context.append_basic_block(self.function, "sqrt.body");
        let done = self.context.append_basic_block(self.function, "sqrt.done");
        self.build(
            self.builder.build_unconditional_branch(header),
            "sqrt branch",
        )?;
        self.builder.position_at_end(header);
        let guess_phi = self.build(self.builder.build_phi(int_ty, "sqrt guess"), "sqrt phi")?;
        let initial = self.int_const(int_ty, 1u128 << width.div_ceil(2));
        guess_phi.add_incoming(&[(&initial, preheader)]);
        let guess = guess_phi.as_basic_value().into_int_value();
        let quotient = self.build(
            self.builder
                .build_int_unsigned_div(adjusted.into_int_value(), guess, "sqrt quotient"),
            "sqrt quotient",
        )?;
        let sum = self.build(
            self.builder
                .build_int_add(guess, quotient.into_int_value(), "sqrt sum"),
            "sqrt sum",
        )?;
        let next = self.build(
            self.builder
                .build_right_shift(sum.into_int_value(), one, false, "sqrt next"),
            "sqrt next",
        )?;
        let converged = self.int_compare(IntPredicate::UGE, next.into_int_value(), guess)?;
        self.build(
            self.builder.build_conditional_branch(converged, done, body),
            "sqrt branch",
        )?;
        self.builder.position_at_end(body);
        self.build(
            self.builder.build_unconditional_branch(header),
            "sqrt latch",
        )?;
        guess_phi.add_incoming(&[(&next, body)]);
        self.builder.position_at_end(done);
        let _ = zero;
        self.build(
            self.builder
                .build_select(small, value, guess, "sqrt select"),
            "sqrt select",
        )
    }

    pub(crate) fn int_ilog(
        &self,
        op: IntNumericOp,
        value: IntValue<'ctx>,
        args: &[Operand],
        signed: bool,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let zero = int_ty.const_zero();
        if signed {
            let positive = self.int_compare(IntPredicate::SGT, value, zero)?;
            self.check_or_panic(positive, span, INT_NON_POSITIVE_LOG)?;
        } else {
            let nonzero = self.int_compare(IntPredicate::NE, value, zero)?;
            self.check_or_panic(nonzero, span, INT_NON_POSITIVE_LOG)?;
        }
        if op == IntNumericOp::Ilog2 {
            let zeros = self
                .int_leading_trailing_zeros("ctlz", value)?
                .into_int_value();
            let result = self.build(
                self.builder.build_int_sub(
                    self.int_const(int_ty, u128::from(width - 1)),
                    zeros,
                    "ilog2",
                ),
                "ilog2",
            )?;
            return self.resize_to_u32_pub(result.into_int_value());
        }
        let mut divisor_value = self.int_const(int_ty, 10);
        if op == IntNumericOp::Ilog {
            let base = self.load_operand(&args[0])?.into_int_value();
            if signed {
                let valid = self.int_compare(IntPredicate::SGE, base, self.int_const(int_ty, 2))?;
                self.check_or_panic(valid, span, INT_INVALID_LOG_BASE)?;
            } else {
                let valid = self.int_compare(IntPredicate::UGE, base, self.int_const(int_ty, 2))?;
                self.check_or_panic(valid, span, INT_INVALID_LOG_BASE)?;
            }
            divisor_value = base;
        }
        let preheader = self
            .builder
            .get_insert_block()
            .ok_or_else(|| CodegenError::internal("ilog without block"))?;
        let header = self
            .context
            .append_basic_block(self.function, "ilog.header");
        let latch = self.context.append_basic_block(self.function, "ilog.latch");
        let done = self.context.append_basic_block(self.function, "ilog.done");
        self.build(
            self.builder.build_unconditional_branch(header),
            "ilog branch",
        )?;
        self.builder.position_at_end(header);
        let current_phi = self.build(self.builder.build_phi(int_ty, "ilog current"), "ilog phi")?;
        let count_phi = self.build(self.builder.build_phi(int_ty, "ilog count"), "ilog phi")?;
        current_phi.add_incoming(&[(&value, preheader)]);
        count_phi.add_incoming(&[(&zero, preheader)]);
        let current = current_phi.as_basic_value().into_int_value();
        let count = count_phi.as_basic_value().into_int_value();
        let at_least = self.int_compare(IntPredicate::UGE, current, divisor_value)?;
        self.build(
            self.builder.build_conditional_branch(at_least, latch, done),
            "ilog branch",
        )?;
        self.builder.position_at_end(latch);
        let next_current = self.build(
            self.builder
                .build_int_unsigned_div(current, divisor_value, "ilog divide"),
            "ilog divide",
        )?;
        let next_count = self.build(
            self.builder
                .build_int_add(count, int_ty.const_int(1, false), "ilog count"),
            "ilog count",
        )?;
        self.build(
            self.builder.build_unconditional_branch(header),
            "ilog latch",
        )?;
        current_phi.add_incoming(&[(&next_current, latch)]);
        count_phi.add_incoming(&[(&next_count, latch)]);
        self.builder.position_at_end(done);
        self.resize_to_u32_pub(count)
    }

    pub(crate) fn resize_to_u32_pub(
        &self,
        value: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let resized = self.resize_int(value, self.i32_type()?)?;
        Ok(resized.into())
    }

    pub(crate) fn int_unbounded_shift(
        &self,
        left: bool,
        value: IntValue<'ctx>,
        amount_operand: &Operand,
        signed: bool,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let i32_ty = self.i32_type()?;
        let amount = self.load_operand(amount_operand)?.into_int_value();
        let out_of_range = self.int_compare(
            IntPredicate::UGE,
            amount,
            i32_ty.const_int(u64::from(width), false),
        )?;
        let safe_amount = self.build(
            self.builder.build_select(
                out_of_range,
                i32_ty.const_zero(),
                amount,
                "unbounded amount",
            ),
            "unbounded amount",
        )?;
        let shift_amount = self.resize_int(safe_amount.into_int_value(), int_ty)?;
        let shifted = if left {
            self.build(
                self.builder
                    .build_left_shift(value, shift_amount, "unbounded shift"),
                "unbounded shift",
            )?
        } else {
            self.build(
                self.builder
                    .build_right_shift(value, shift_amount, signed, "unbounded shift"),
                "unbounded shift",
            )?
        };
        let out_value = if left {
            int_ty.const_zero()
        } else if signed {
            self.build(
                self.builder.build_right_shift(
                    value,
                    self.int_const(int_ty, u128::from(width - 1)),
                    true,
                    "unbounded sign",
                ),
                "unbounded sign",
            )?
        } else {
            int_ty.const_zero()
        };
        self.build(
            self.builder
                .build_select(out_of_range, out_value, shifted, "unbounded select"),
            "unbounded select",
        )
    }

    pub(crate) fn int_to_le_bytes(
        &self,
        value: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let count = int_ty.get_bit_width() / 8;
        let array_ty = self.context.i8_type().array_type(count);
        let mut array = array_ty.get_undef();
        for index in 0..count {
            let shift = index * 8;
            let shifted = self.build(
                self.builder.build_right_shift(
                    value,
                    int_ty.const_int(u64::from(shift), false),
                    false,
                    "byte shift",
                ),
                "byte shift",
            )?;
            let byte = self.build(
                self.builder.build_int_truncate(
                    shifted.into_int_value(),
                    self.context.i8_type(),
                    "byte",
                ),
                "byte truncate",
            )?;
            array = self
                .build(
                    self.builder
                        .build_insert_value(array, byte, index, "byte array"),
                    "byte array insert",
                )?
                .into_array_value();
        }
        Ok(array.into())
    }

    pub(crate) fn int_from_le_bytes(
        &self,
        operand: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let array = self.load_operand(operand)?.into_array_value();
        let count = array.get_type().len();
        let int_ty = self.mapper.integer_type((count as u16) * 8)?;
        let mut result = int_ty.const_zero();
        for index in 0..count {
            let byte = self
                .build(
                    self.builder.build_extract_value(array, index, "byte"),
                    "byte extract",
                )?
                .into_int_value();
            let extended = self.build(
                self.builder
                    .build_int_cast_sign_flag(byte, int_ty, false, "byte extend"),
                "byte extend",
            )?;
            let shifted = self.build(
                self.builder.build_left_shift(
                    extended.into_int_value(),
                    int_ty.const_int(u64::from(index * 8), false),
                    "byte place",
                ),
                "byte place",
            )?;
            result = self.build(
                self.builder
                    .build_or(result, shifted.into_int_value(), "byte accumulate"),
                "byte accumulate",
            )?;
        }
        Ok(result.into())
    }

    pub(crate) fn int_carry_borrow(
        &self,
        carry: bool,
        value: IntValue<'ctx>,
        args: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let rhs = self.load_operand(&args[0])?.into_int_value();
        let flag = self.load_operand(&args[1])?.into_int_value();
        let flag_wide = self.build(
            self.builder.build_int_z_extend(flag, int_ty, "flag extend"),
            "flag extend",
        )?;
        let (partial, first) = if carry {
            self.int_overflow_binary(false, false, false, value, rhs)?
        } else {
            // Borrowing uses unsigned subtraction with overflow.
            self.int_overflow_binary(false, false, true, value, rhs)?
        };
        let (result, second) = if carry {
            self.int_overflow_binary(
                false,
                false,
                false,
                partial.into_int_value(),
                flag_wide.into_int_value(),
            )?
        } else {
            self.int_overflow_binary(
                false,
                false,
                true,
                partial.into_int_value(),
                flag_wide.into_int_value(),
            )?
        };
        let overflow = self.build(
            self.builder.build_or(first, second, "carry flag"),
            "carry flag",
        )?;
        self.overflow_pair(result.into_int_value(), overflow.into_int_value())
    }

    pub(crate) fn int_carrying_mul(
        &self,
        with_add: bool,
        value: IntValue<'ctx>,
        args: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_ty = value.get_type();
        let width = int_ty.get_bit_width();
        let wide_bits = std::num::NonZeroU32::new(width * 2)
            .ok_or_else(|| CodegenError::internal("zero-width wide integer"))?;
        let wide_ty = self
            .context
            .custom_width_int_type(wide_bits)
            .map_err(|message| CodegenError::internal(format!("wide integer type: {message}")))?;
        let rhs = self.load_operand(&args[0])?.into_int_value();
        let carry = self.load_operand(&args[1])?.into_int_value();
        let lhs_wide = self.build(
            self.builder
                .build_int_cast_sign_flag(value, wide_ty, false, "mul lhs"),
            "mul lhs",
        )?;
        let rhs_wide = self.build(
            self.builder
                .build_int_cast_sign_flag(rhs, wide_ty, false, "mul rhs"),
            "mul rhs",
        )?;
        let carry_wide = self.build(
            self.builder
                .build_int_cast_sign_flag(carry, wide_ty, false, "mul carry"),
            "mul carry",
        )?;
        let product = self.build(
            self.builder.build_int_mul(
                lhs_wide.into_int_value(),
                rhs_wide.into_int_value(),
                "mul wide",
            ),
            "mul wide",
        )?;
        let mut total = self.build(
            self.builder.build_int_add(
                product.into_int_value(),
                carry_wide.into_int_value(),
                "mul total",
            ),
            "mul total",
        )?;
        if with_add {
            let add = self.load_operand(&args[2])?.into_int_value();
            let add_wide = self.build(
                self.builder
                    .build_int_cast_sign_flag(add, wide_ty, false, "mul add"),
                "mul add",
            )?;
            total = self.build(
                self.builder.build_int_add(
                    total.into_int_value(),
                    add_wide.into_int_value(),
                    "mul add",
                ),
                "mul add",
            )?;
        }
        let low = self.build(
            self.builder
                .build_int_truncate(total.into_int_value(), int_ty, "mul low"),
            "mul low",
        )?;
        let shifted = self.build(
            self.builder.build_right_shift(
                total.into_int_value(),
                wide_ty.const_int(u64::from(width), false),
                false,
                "mul high shift",
            ),
            "mul high shift",
        )?;
        let high = self.build(
            self.builder
                .build_int_truncate(shifted.into_int_value(), int_ty, "mul high"),
            "mul high",
        )?;
        let pair_ty = self
            .context
            .struct_type(&[int_ty.into(), int_ty.into()], false);
        let mut pair = pair_ty.get_undef();
        pair = self
            .build(
                self.builder
                    .build_insert_value(pair, low.into_int_value(), 0, "pair low"),
                "pair insert",
            )?
            .into_struct_value();
        pair = self
            .build(
                self.builder
                    .build_insert_value(pair, high.into_int_value(), 1, "pair high"),
                "pair insert",
            )?
            .into_struct_value();
        Ok(pair.into())
    }
}
