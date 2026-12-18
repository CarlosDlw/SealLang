//! Integer method semantics.

use super::*;

struct NumericCall<'a> {
    op: seal_methods::IntNumericOp,
    value: u128,
    width: u32,
    signed: bool,
    receiver_ty: TyId,
    args: &'a [Operand],
    result_ty: TyId,
    span: Span,
}

impl<'a> Interpreter<'a> {
    pub(super) fn integer_intrinsic(
        &mut self,
        owner: MethodOwner,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        args: &[Operand],
        result_ty: TyId,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let ConstValue::Int { bits, ty } = value else {
            return Err(self.error(
                EvalErrorKind::Internal("integer method received a non-integer".into()),
                span,
            ));
        };
        let (width, signed) = self.integer_info(*ty, span)?;
        let signed = signed && owner == MethodOwner::Int;
        let value = ops::truncate(*bits, width);
        if let IntrinsicOp::IntNumeric(op) = intrinsic {
            return self.numeric_intrinsic(NumericCall {
                op,
                value,
                width,
                signed,
                receiver_ty: *ty,
                args,
                result_ty,
                span,
            });
        }
        let result = match intrinsic {
            IntrinsicOp::IntAbs => {
                let value = ops::sign_extend(value, width);
                ops::truncate(value.wrapping_abs() as u128, width)
            }
            IntrinsicOp::IntSignum => {
                if signed {
                    let value = ops::sign_extend(value, width);
                    ops::normalize_signed(value.signum(), width)
                } else {
                    u128::from(value != 0)
                }
            }
            IntrinsicOp::IntMin | IntrinsicOp::IntMax => {
                let other = self.int_argument(&args[0], span)?;
                let less = if signed {
                    ops::sign_extend(value, width) < ops::sign_extend(other, width)
                } else {
                    value < other
                };
                if (intrinsic == IntrinsicOp::IntMin) == less {
                    value
                } else {
                    ops::truncate(other, width)
                }
            }
            IntrinsicOp::IntClamp => {
                let minimum = self.int_argument(&args[0], span)?;
                let maximum = self.int_argument(&args[1], span)?;
                let ordered = if signed {
                    ops::sign_extend(minimum, width) <= ops::sign_extend(maximum, width)
                } else {
                    minimum <= maximum
                };
                if !ordered {
                    return Err(self.error(
                        EvalErrorKind::Panic("`clamp` requires minimum <= maximum".to_owned()),
                        span,
                    ));
                }
                let below = if signed {
                    ops::sign_extend(value, width) < ops::sign_extend(minimum, width)
                } else {
                    value < minimum
                };
                let above = if signed {
                    ops::sign_extend(value, width) > ops::sign_extend(maximum, width)
                } else {
                    value > maximum
                };
                if below {
                    ops::truncate(minimum, width)
                } else if above {
                    ops::truncate(maximum, width)
                } else {
                    value
                }
            }
            IntrinsicOp::IntWrappingAdd
            | IntrinsicOp::IntWrappingSub
            | IntrinsicOp::IntWrappingMul => {
                let other = self.int_argument(&args[0], span)?;
                let result = match intrinsic {
                    IntrinsicOp::IntWrappingAdd => value.wrapping_add(other),
                    IntrinsicOp::IntWrappingSub => value.wrapping_sub(other),
                    _ => value.wrapping_mul(other),
                };
                ops::truncate(result, width)
            }
            IntrinsicOp::IntSaturatingAdd
            | IntrinsicOp::IntSaturatingSub
            | IntrinsicOp::IntSaturatingMul => {
                let other = self.int_argument(&args[0], span)?;
                self.saturating(intrinsic, value, other, width, signed, span)?
            }
            IntrinsicOp::IntCountOnes => u128::from(value.count_ones()),
            IntrinsicOp::IntLeadingZeros => u128::from(if value == 0 {
                width
            } else {
                value.leading_zeros() - (128 - width)
            }),
            IntrinsicOp::IntTrailingZeros => u128::from(if value == 0 {
                width
            } else {
                value.trailing_zeros()
            }),
            IntrinsicOp::IntRotateLeft | IntrinsicOp::IntRotateRight => {
                let amount = self.int_argument(&args[0], span)? as u32 % width;
                if width >= 128 {
                    if intrinsic == IntrinsicOp::IntRotateLeft {
                        value.rotate_left(amount)
                    } else {
                        value.rotate_right(amount)
                    }
                } else if amount == 0 {
                    value
                } else if intrinsic == IntrinsicOp::IntRotateLeft {
                    ops::truncate((value << amount) | (value >> (width - amount)), width)
                } else {
                    ops::truncate((value >> amount) | (value << (width - amount)), width)
                }
            }
            IntrinsicOp::IntSwapBytes => {
                if width <= 8 {
                    value
                } else {
                    let bytes = (width / 8) as usize;
                    let mut swapped = 0u128;
                    for index in 0..bytes {
                        swapped = (swapped << 8) | ((value >> (index * 8)) & 0xff);
                    }
                    swapped
                }
            }
            IntrinsicOp::IntOverflowingAdd => {
                let other = self.int_argument(&args[0], span)?;
                let (wrapped, overflow) =
                    seal_interp::numeric::overflowing_add(value, other, width, signed);
                return Ok(ConstValue::Tuple(vec![
                    ConstValue::Int {
                        bits: wrapped,
                        ty: *ty,
                    },
                    ConstValue::Bool(overflow),
                ]));
            }
            IntrinsicOp::IntToBeBytes => {
                let Some(bytes) = seal_interp::numeric::to_be_bytes(value, width) else {
                    return Err(self.error(
                        EvalErrorKind::Internal("unsupported integer width for bytes".into()),
                        span,
                    ));
                };
                let element = match self.hir.ty_ctxt().kind(result_ty) {
                    TyKind::Array { element, .. } => element,
                    _ => {
                        return Err(self.error(
                            EvalErrorKind::Internal("integer bytes result is not an array".into()),
                            span,
                        ));
                    }
                };
                let count = (width / 8) as usize;
                return Ok(ConstValue::Array(
                    bytes[..count]
                        .iter()
                        .map(|byte| ConstValue::Int {
                            bits: u128::from(*byte),
                            ty: element,
                        })
                        .collect(),
                ));
            }
            IntrinsicOp::IntFromBeBytes => {
                let bytes = self.byte_array_argument(&args[0], span)?;
                ops::truncate(seal_interp::numeric::from_be_bytes(&bytes), width)
            }
            IntrinsicOp::IntCastSigned => {
                return Ok(ConstValue::Int {
                    bits: seal_interp::numeric::cast_signed(value, width),
                    ty: result_ty,
                });
            }
            IntrinsicOp::IntIsAsciiUppercase => {
                return Ok(ConstValue::Bool(seal_interp::numeric::is_ascii_uppercase(
                    value as u8,
                )));
            }
            IntrinsicOp::IntAsAsciiUnchecked => {
                return match seal_interp::numeric::as_ascii_unchecked(value as u8) {
                    Ok(character) => Ok(ConstValue::Char(character)),
                    Err(_) => Err(self.error(
                        EvalErrorKind::Panic(seal_methods::ASCII_UNCHECKED_PRECONDITION.to_owned()),
                        span,
                    )),
                };
            }
            IntrinsicOp::IntWideningMul => {
                let other = self.int_argument(&args[0], span)?;
                let Some(result) = seal_interp::numeric::widening_mul(value, other, width) else {
                    return Err(self.error(
                        EvalErrorKind::Internal("unsupported widening width".into()),
                        span,
                    ));
                };
                return Ok(ConstValue::Int {
                    bits: result,
                    ty: result_ty,
                });
            }
            _ => {
                return Err(self.error(
                    EvalErrorKind::Internal("non-integer intrinsic in the integer path".into()),
                    span,
                ));
            }
        };
        let ty = if matches!(
            intrinsic,
            IntrinsicOp::IntCountOnes
                | IntrinsicOp::IntLeadingZeros
                | IntrinsicOp::IntTrailingZeros
        ) {
            result_ty
        } else {
            *ty
        };
        Ok(ConstValue::Int { bits: result, ty })
    }

    fn numeric_intrinsic(&mut self, call: NumericCall<'_>) -> Result<ConstValue, EvalError> {
        let NumericCall {
            op,
            value,
            width,
            signed,
            receiver_ty,
            args,
            result_ty,
            span,
        } = call;
        let bytes = if matches!(
            op,
            seal_methods::IntNumericOp::FromLeBytes | seal_methods::IntNumericOp::FromNeBytes
        ) {
            Some(self.byte_array_argument(&args[0], span)?)
        } else {
            None
        };
        let mut numeric_args = Vec::with_capacity(args.len());
        for (index, operand) in args.iter().enumerate() {
            if bytes.is_some() && index == 0 {
                continue;
            }
            let argument = self.read_operand(operand, span)?;
            let raw = match argument {
                ConstValue::Int { bits, .. } => bits,
                ConstValue::Bool(flag) => u128::from(flag),
                _ => {
                    return Err(self.error(
                        EvalErrorKind::Internal("numeric method argument is not scalar".into()),
                        span,
                    ));
                }
            };
            numeric_args.push(raw);
        }
        let outcome = seal_interp::numeric::eval_int_numeric(
            op,
            value,
            width,
            signed,
            &numeric_args,
            bytes.as_deref(),
        )
        .map_err(|fault| {
            let message = match fault {
                seal_interp::numeric::NumericFault::DivisionByZero => {
                    seal_methods::INT_DIVISION_BY_ZERO
                }
                seal_interp::numeric::NumericFault::Overflow => seal_methods::INT_OVERFLOW,
                seal_interp::numeric::NumericFault::InvalidShift => seal_methods::INT_INVALID_SHIFT,
                seal_interp::numeric::NumericFault::NonPositiveLog => {
                    seal_methods::INT_NON_POSITIVE_LOG
                }
                seal_interp::numeric::NumericFault::InvalidLogBase => {
                    seal_methods::INT_INVALID_LOG_BASE
                }
                seal_interp::numeric::NumericFault::NegativeSqrt => seal_methods::INT_NEGATIVE_SQRT,
                seal_interp::numeric::NumericFault::Precondition
                | seal_interp::numeric::NumericFault::InvalidWidth => {
                    seal_methods::INT_UNCHECKED_PRECONDITION
                }
            };
            self.error(EvalErrorKind::Panic(message.to_owned()), span)
        })?;
        match outcome {
            seal_interp::numeric::NumericValue::Int(bits) => Ok(ConstValue::Int {
                bits,
                ty: result_ty,
            }),
            seal_interp::numeric::NumericValue::Bool(flag) => Ok(ConstValue::Bool(flag)),
            seal_interp::numeric::NumericValue::IntBool(bits, overflow) => {
                Ok(ConstValue::Tuple(vec![
                    ConstValue::Int {
                        bits,
                        ty: receiver_ty,
                    },
                    ConstValue::Bool(overflow),
                ]))
            }
            seal_interp::numeric::NumericValue::IntInt(first, second) => {
                Ok(ConstValue::Tuple(vec![
                    ConstValue::Int {
                        bits: first,
                        ty: receiver_ty,
                    },
                    ConstValue::Int {
                        bits: second,
                        ty: receiver_ty,
                    },
                ]))
            }
            seal_interp::numeric::NumericValue::Bytes(bytes, count) => {
                let element = match self.hir.ty_ctxt().kind(result_ty) {
                    TyKind::Array { element, .. } => element,
                    _ => {
                        return Err(self.error(
                            EvalErrorKind::Internal("integer bytes result is not an array".into()),
                            span,
                        ));
                    }
                };
                Ok(ConstValue::Array(
                    bytes[..count]
                        .iter()
                        .map(|byte| ConstValue::Int {
                            bits: u128::from(*byte),
                            ty: element,
                        })
                        .collect(),
                ))
            }
        }
    }

    fn byte_array_argument(&mut self, operand: &Operand, span: Span) -> Result<Vec<u8>, EvalError> {
        let value = self.read_operand(operand, span)?;
        let ConstValue::Array(elements) = value else {
            return Err(self.error(
                EvalErrorKind::Internal("byte array argument is not an array".into()),
                span,
            ));
        };
        let mut bytes = Vec::with_capacity(elements.len());
        for element in elements {
            let ConstValue::Int { bits, .. } = element else {
                return Err(self.error(
                    EvalErrorKind::Internal("byte array element is not an integer".into()),
                    span,
                ));
            };
            bytes.push(bits as u8);
        }
        Ok(bytes)
    }

    fn saturating(
        &self,
        intrinsic: IntrinsicOp,
        lhs: u128,
        rhs: u128,
        width: u32,
        signed: bool,
        span: Span,
    ) -> Result<u128, EvalError> {
        if signed {
            let minimum = if width >= 128 {
                i128::MIN
            } else {
                -(1i128 << (width - 1))
            };
            let maximum = if width >= 128 {
                i128::MAX
            } else {
                (1i128 << (width - 1)) - 1
            };
            let lhs = ops::sign_extend(lhs, width);
            let rhs = ops::sign_extend(rhs, width);
            let result = match intrinsic {
                IntrinsicOp::IntSaturatingAdd => lhs.saturating_add(rhs),
                IntrinsicOp::IntSaturatingSub => lhs.saturating_sub(rhs),
                _ => lhs.saturating_mul(rhs),
            };
            if result < minimum {
                Ok(ops::normalize_signed(minimum, width))
            } else if result > maximum {
                Ok(ops::normalize_signed(maximum, width))
            } else {
                Ok(ops::normalize_signed(result, width))
            }
        } else {
            let maximum = if width >= 128 {
                u128::MAX
            } else {
                (1u128 << width) - 1
            };
            let result = match intrinsic {
                IntrinsicOp::IntSaturatingAdd => lhs.saturating_add(rhs),
                IntrinsicOp::IntSaturatingSub => lhs.saturating_sub(rhs),
                _ => lhs.saturating_mul(rhs),
            };
            let _ = span;
            Ok(result.min(maximum))
        }
    }
}
