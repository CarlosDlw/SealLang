//! Compiler-provided methods, executed with every access checked.
//!
//! `seal-methods` is the closed catalog of methods the language implements for
//! its own types: an integer's `wrapping_add`, an array's `swap`, a raw
//! pointer's `read`, a string's `char_at`. The catalog is symbolic — code
//! generation chooses the instruction — so the interpreter answers each entry
//! with the same rule the backend uses.
//!
//! A receiver and its arguments arrive as places, and a place is a path into a
//! slot or a byte range in the heap, so a scalar method reads the value it was
//! given and a sequence method reads and writes through the same resolution
//! every other access uses. Nothing here reaches outside the value model: a
//! pointer carries a region and an offset, and reading or writing it goes
//! through the heap's bounds and alignment checks.
//!
//! The families are split by receiver shape, because that is what decides how a
//! method is executed: [`scalar`](self) for the scalar owners, `pointer` for raw
//! pointers, and `sequence` for arrays and slices.

use seal_interp::ConstValue;
use seal_methods::{
    IntrinsicOp, MethodDef, MethodId, MethodOwner, STR_CHAR_AT_NOT_BOUNDARY,
    STR_CHAR_AT_OUT_OF_BOUNDS,
};
use seal_mir::{IntrinsicReceiver, Operand};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{IntTy, TyId, TyKind, UintTy};

use crate::error::VmError;
use crate::interp::Machine;
use crate::ops;
use crate::place::Resolved;

mod pointer;
mod sequence;

struct NumericCall<'a> {
    op: seal_methods::IntNumericOp,
    value: u128,
    width: u32,
    signed: bool,
    receiver_ty: TyId,
    args: &'a [Operand],
    span: Span,
}

impl Machine<'_> {
    /// Executes one catalog method.
    pub(crate) fn intrinsic(
        &mut self,
        method: MethodId,
        receiver: &IntrinsicReceiver,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let definition = method.def();
        match definition.owner {
            MethodOwner::Array | MethodOwner::Slice => {
                self.sequence_intrinsic(*definition, receiver, args, span)
            }
            MethodOwner::RawPtr => self.pointer_intrinsic(*definition, receiver, args, span),
            _ => self.scalar_intrinsic(*definition, receiver, args, span),
        }
    }

    /// Executes a method whose receiver is a scalar or a string.
    fn scalar_intrinsic(
        &mut self,
        definition: MethodDef,
        receiver: &IntrinsicReceiver,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        // `bool::toggle` is the one scalar method that writes its receiver, so it
        // is the only one that needs the place rather than the value.
        if definition.intrinsic == IntrinsicOp::BoolToggle {
            let IntrinsicReceiver::Place(place) = receiver else {
                return Err(self.shape_fault("`bool::toggle`", "a non-place receiver", span));
            };
            let resolved = self.resolve_place(place, span)?;
            let ConstValue::Bool(value) = self.read_resolved(&resolved, span)? else {
                return Err(self.shape_fault("`bool::toggle`", "a non-bool receiver", span));
            };
            self.write_resolved(&resolved, ConstValue::Bool(!value), span)?;
            return Ok(ConstValue::Unit);
        }
        if matches!(
            definition.intrinsic,
            IntrinsicOp::IntMakeAsciiUppercase | IntrinsicOp::IntMakeAsciiLowercase
        ) {
            let IntrinsicReceiver::Place(place) = receiver else {
                return Err(self.shape_fault(
                    "an ASCII mutation method",
                    "a non-place receiver",
                    span,
                ));
            };
            let resolved = self.resolve_place(place, span)?;
            let ConstValue::Int { bits, ty } = self.read_resolved(&resolved, span)? else {
                return Err(self.shape_fault(
                    "an ASCII mutation method",
                    "a non-integer receiver",
                    span,
                ));
            };
            let byte = if definition.intrinsic == IntrinsicOp::IntMakeAsciiUppercase {
                seal_interp::numeric::make_ascii_uppercase(bits as u8)
            } else {
                seal_interp::numeric::make_ascii_lowercase(bits as u8)
            };
            self.write_resolved(
                &resolved,
                ConstValue::Int {
                    bits: u128::from(byte),
                    ty,
                },
                span,
            )?;
            return Ok(ConstValue::Unit);
        }
        let (value, receiver_ty) = self.intrinsic_receiver(receiver, span)?;
        let same = receiver_ty.unwrap_or_else(|| self.value_ty(&value));
        match definition.owner {
            MethodOwner::Int | MethodOwner::Uint => {
                self.integer_intrinsic(definition.intrinsic, &value, args, same, span)
            }
            MethodOwner::Float => self.float_intrinsic(definition.intrinsic, &value, args, span),
            MethodOwner::Bool => self.bool_intrinsic(definition.intrinsic, &value, span),
            MethodOwner::Char => self.char_intrinsic(definition.intrinsic, &value, span),
            MethodOwner::Str => self.text_intrinsic(definition.intrinsic, &value, args, span),
            other => Err(self.unsupported(format!("`{}` intrinsic", other.as_str()), span)),
        }
    }

    /// Reads the receiver of an intrinsic method.
    pub(crate) fn intrinsic_receiver(
        &mut self,
        receiver: &IntrinsicReceiver,
        span: Span,
    ) -> Result<(ConstValue, Option<TyId>), VmError> {
        match receiver {
            IntrinsicReceiver::Place(place) => {
                let resolved = self.resolve_place(place, span)?;
                let ty = resolved.ty();
                Ok((self.read_resolved(&resolved, span)?, Some(ty)))
            }
            IntrinsicReceiver::Value(operand) => Ok((self.read_operand(operand, span)?, None)),
        }
    }

    /// Returns the pointee type a pointer value carries, when it carries one.
    ///
    /// A receiver that is a value rather than a place has no static type to read
    /// here, but a pointer still knows what it points at, and that is what makes
    /// `add` step by the pointee's size.
    pub(crate) fn carried_pointee(&self, value: &ConstValue) -> Option<TyId> {
        match value {
            ConstValue::RawPtr { pointee, .. } | ConstValue::Ref { pointee, .. } => Some(*pointee),
            ConstValue::Slice { element, .. } | ConstValue::RawSlice { element, .. } => {
                Some(self.env.types().slice_ty(*element))
            }
            _ => None,
        }
    }

    /// Returns the type a value carries, when it carries one.
    ///
    /// Only the typed scalars store their type; every other family gets its
    /// result type from the catalog, never from the value.
    fn value_ty(&self, value: &ConstValue) -> TyId {
        match value {
            ConstValue::Int { ty, .. }
            | ConstValue::Float { ty, .. }
            | ConstValue::Str { ty, .. } => *ty,
            _ => self.env.types().unit_ty(),
        }
    }

    /// Executes one integer method.
    fn integer_intrinsic(
        &mut self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        args: &[Operand],
        same: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let (bits, ty) = match value {
            ConstValue::Int { bits, ty } => (*bits, *ty),
            other => {
                return Err(self.shape_fault("integer method", crate::store::shape(other), span));
            }
        };
        let (width, signed) = ops::int_info(self.env.types(), self.pointer_width, ty)
            .ok_or_else(|| self.shape_fault("integer method", "a non-integer receiver", span))?;
        let signed = signed && matches!(self.kind(ty), TyKind::Int(_));
        let value = ops::truncate(bits, width);
        let count_ty = self.env.types().uint_ty(UintTy::U32);
        if let IntrinsicOp::IntNumeric(op) = intrinsic {
            return self.numeric_intrinsic(NumericCall {
                op,
                value,
                width,
                signed,
                receiver_ty: ty,
                args,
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
                    return Err(self.panic(
                        "`clamp` requires minimum <= maximum".to_owned(),
                        None,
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
                saturating(intrinsic, value, other, width, signed)
            }
            IntrinsicOp::IntCountOnes => {
                return Ok(ConstValue::Int {
                    bits: u128::from(value.count_ones()),
                    ty: count_ty,
                });
            }
            IntrinsicOp::IntLeadingZeros => {
                let zeros = if value == 0 {
                    width
                } else {
                    value.leading_zeros() - (128 - width)
                };
                return Ok(ConstValue::Int {
                    bits: u128::from(zeros),
                    ty: count_ty,
                });
            }
            IntrinsicOp::IntTrailingZeros => {
                let zeros = if value == 0 {
                    width
                } else {
                    value.trailing_zeros()
                };
                return Ok(ConstValue::Int {
                    bits: u128::from(zeros),
                    ty: count_ty,
                });
            }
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
                    ConstValue::Int { bits: wrapped, ty },
                    ConstValue::Bool(overflow),
                ]));
            }
            IntrinsicOp::IntToBeBytes => {
                let Some(bytes) = seal_interp::numeric::to_be_bytes(value, width) else {
                    return Err(self.unsupported("unsupported integer width for bytes", span));
                };
                let byte_ty = self.env.types().uint_ty(UintTy::U8);
                let count = (width / 8) as usize;
                return Ok(ConstValue::Array(
                    bytes[..count]
                        .iter()
                        .map(|byte| ConstValue::Int {
                            bits: u128::from(*byte),
                            ty: byte_ty,
                        })
                        .collect(),
                ));
            }
            IntrinsicOp::IntFromBeBytes => {
                let bytes = self.byte_array_argument(&args[0], span)?;
                ops::truncate(seal_interp::numeric::from_be_bytes(&bytes), width)
            }
            IntrinsicOp::IntCastSigned => {
                let signed_ty = match width {
                    8 => self.env.types().int_ty(IntTy::I8),
                    16 => self.env.types().int_ty(IntTy::I16),
                    32 => self.env.types().int_ty(IntTy::I32),
                    64 => self.env.types().int_ty(IntTy::I64),
                    128 => self.env.types().int_ty(IntTy::I128),
                    _ => self.env.types().int_ty(IntTy::Isize),
                };
                return Ok(ConstValue::Int {
                    bits: seal_interp::numeric::cast_signed(value, width),
                    ty: signed_ty,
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
                    Err(_) => Err(self.panic(
                        seal_methods::ASCII_UNCHECKED_PRECONDITION.to_owned(),
                        None,
                        span,
                    )),
                };
            }
            IntrinsicOp::IntWideningMul => {
                let other = self.int_argument(&args[0], span)?;
                let Some(widened) = seal_interp::numeric::widening_mul(value, other, width) else {
                    return Err(self.unsupported("unsupported widening width", span));
                };
                let widened_ty = match width {
                    8 => self.env.types().uint_ty(UintTy::U16),
                    16 => self.env.types().uint_ty(UintTy::U32),
                    32 => self.env.types().uint_ty(UintTy::U64),
                    64 => self.env.types().uint_ty(UintTy::U128),
                    _ => return Err(self.unsupported("unsupported widening width", span)),
                };
                return Ok(ConstValue::Int {
                    bits: widened,
                    ty: widened_ty,
                });
            }
            other => {
                return Err(self.unsupported(format!("`{other:?}` in the integer family"), span));
            }
        };
        let _ = same;
        Ok(ConstValue::Int { bits: result, ty })
    }

    fn numeric_intrinsic(&mut self, call: NumericCall<'_>) -> Result<ConstValue, VmError> {
        let NumericCall {
            op,
            value,
            width,
            signed,
            receiver_ty,
            args,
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
                    return Err(self.shape_fault(
                        "numeric method argument",
                        crate::store::shape(&argument),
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
            self.panic(message.to_owned(), None, span)
        })?;
        let count_ty = self.env.types().uint_ty(UintTy::U32);
        let unsigned_same = || match width {
            8 => self.env.types().uint_ty(UintTy::U8),
            16 => self.env.types().uint_ty(UintTy::U16),
            32 => self.env.types().uint_ty(UintTy::U32),
            64 => self.env.types().uint_ty(UintTy::U64),
            128 => self.env.types().uint_ty(UintTy::U128),
            _ => self.env.types().uint_ty(UintTy::Usize),
        };
        match outcome {
            seal_interp::numeric::NumericValue::Int(bits) => {
                let result_ty = match op {
                    seal_methods::IntNumericOp::CountZeros
                    | seal_methods::IntNumericOp::LeadingOnes
                    | seal_methods::IntNumericOp::TrailingOnes
                    | seal_methods::IntNumericOp::BitWidth
                    | seal_methods::IntNumericOp::Ilog
                    | seal_methods::IntNumericOp::Ilog2
                    | seal_methods::IntNumericOp::Ilog10 => count_ty,
                    seal_methods::IntNumericOp::AbsDiff if signed => unsigned_same(),
                    _ => receiver_ty,
                };
                Ok(ConstValue::Int {
                    bits,
                    ty: result_ty,
                })
            }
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
                let element = self.env.types().uint_ty(UintTy::U8);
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

    fn byte_array_argument(&mut self, operand: &Operand, span: Span) -> Result<Vec<u8>, VmError> {
        let value = self.read_operand(operand, span)?;
        let ConstValue::Array(elements) = value else {
            return Err(self.shape_fault("byte array argument", "a non-array", span));
        };
        let mut bytes = Vec::with_capacity(elements.len());
        for element in elements {
            let ConstValue::Int { bits, .. } = element else {
                return Err(self.shape_fault("byte array argument", "a non-integer element", span));
            };
            bytes.push(bits as u8);
        }
        Ok(bytes)
    }

    /// Executes one floating-point method.
    fn float_intrinsic(
        &mut self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let (bits, ty) = match value {
            ConstValue::Float { bits, ty } => (*bits, *ty),
            other => {
                return Err(self.shape_fault(
                    "floating-point method",
                    crate::store::shape(other),
                    span,
                ));
            }
        };
        let width = ops::float_width(self.env.types(), ty).ok_or_else(|| {
            self.shape_fault("floating-point method", "a non-float receiver", span)
        })?;
        let value = ops::float_value(bits, width);
        let encode = |value: f64| ConstValue::Float {
            bits: ops::float_bits(value, width),
            ty,
        };
        Ok(match intrinsic {
            IntrinsicOp::FloatToBits => ConstValue::Int {
                bits: u128::from(bits),
                ty: if width == 32 {
                    self.env.types().uint_ty(UintTy::U32)
                } else {
                    self.env.types().uint_ty(UintTy::U64)
                },
            },
            IntrinsicOp::FloatFromBits => {
                let raw = self.int_argument(&args[0], span)? as u64;
                ConstValue::Float {
                    bits: if width == 32 {
                        raw & u64::from(u32::MAX)
                    } else {
                        raw
                    },
                    ty,
                }
            }
            IntrinsicOp::FloatAbs => encode(value.abs()),
            IntrinsicOp::FloatSqrt => encode(value.sqrt()),
            IntrinsicOp::FloatFloor => encode(value.floor()),
            IntrinsicOp::FloatCeil => encode(value.ceil()),
            IntrinsicOp::FloatRound => encode(value.round()),
            IntrinsicOp::FloatTrunc => encode(value.trunc()),
            IntrinsicOp::FloatFract => encode(value - value.trunc()),
            IntrinsicOp::FloatIsNan => ConstValue::Bool(value.is_nan()),
            IntrinsicOp::FloatIsFinite => ConstValue::Bool(value.is_finite()),
            IntrinsicOp::FloatIsInfinite => ConstValue::Bool(value.is_infinite()),
            IntrinsicOp::FloatMin | IntrinsicOp::FloatMax => {
                let other = self.float_argument(&args[0], span)?;
                let chosen = if value.is_nan() {
                    other
                } else if other.is_nan()
                    || (intrinsic == IntrinsicOp::FloatMin && value < other)
                    || (intrinsic == IntrinsicOp::FloatMax && value > other)
                {
                    value
                } else {
                    other
                };
                encode(chosen)
            }
            IntrinsicOp::FloatClamp => {
                let minimum = self.float_argument(&args[0], span)?;
                let maximum = self.float_argument(&args[1], span)?;
                if minimum.is_nan() || maximum.is_nan() || minimum > maximum {
                    return Err(self.panic(
                        "`clamp` requires minimum <= maximum".to_owned(),
                        None,
                        span,
                    ));
                }
                let clamped = if value < minimum {
                    minimum
                } else if value > maximum {
                    maximum
                } else {
                    value
                };
                encode(clamped)
            }
            IntrinsicOp::FloatPowi => {
                let exponent = self.int_argument(&args[0], span)? as u32 as i32;
                if width == 32 {
                    encode(f64::from((value as f32).powi(exponent)))
                } else {
                    encode(value.powi(exponent))
                }
            }
            other => {
                return Err(
                    self.unsupported(format!("`{other:?}` in the floating-point family"), span)
                );
            }
        })
    }

    /// Executes one `bool` method.
    fn bool_intrinsic(
        &self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let ConstValue::Bool(value) = value else {
            return Err(self.shape_fault("bool method", "a non-bool receiver", span));
        };
        match intrinsic {
            IntrinsicOp::BoolNot => Ok(ConstValue::Bool(!value)),
            IntrinsicOp::BoolToI32 => Ok(ConstValue::Int {
                bits: u128::from(*value),
                ty: self.env.types().int_ty(IntTy::I32),
            }),
            other => Err(self.unsupported(format!("`{other:?}` in the bool family"), span)),
        }
    }

    /// Executes one `char` method.
    fn char_intrinsic(
        &self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let ConstValue::Char(value) = value else {
            return Err(self.shape_fault("char method", "a non-char receiver", span));
        };
        Ok(match intrinsic {
            IntrinsicOp::CharIsAscii => ConstValue::Bool(value.is_ascii()),
            IntrinsicOp::CharIsAsciiAlphabetic => ConstValue::Bool(value.is_ascii_alphabetic()),
            IntrinsicOp::CharIsAsciiDigit => ConstValue::Bool(value.is_ascii_digit()),
            IntrinsicOp::CharIsAsciiWhitespace => ConstValue::Bool(value.is_ascii_whitespace()),
            IntrinsicOp::CharToAsciiUppercase => ConstValue::Char(value.to_ascii_uppercase()),
            IntrinsicOp::CharToAsciiLowercase => ConstValue::Char(value.to_ascii_lowercase()),
            IntrinsicOp::CharLenUtf8 => ConstValue::Int {
                bits: u128::from(value.len_utf8() as u64),
                ty: self.env.types().uint_ty(UintTy::Usize),
            },
            IntrinsicOp::CharToU32 => ConstValue::Int {
                bits: u128::from(*value as u32),
                ty: self.env.types().uint_ty(UintTy::U32),
            },
            other => {
                return Err(self.unsupported(format!("`{other:?}` in the char family"), span));
            }
        })
    }

    /// Executes one string method.
    ///
    /// A string value is either an interned literal or a byte range in the heap,
    /// which is what a `*str` over allocator-owned bytes is. Both answer the same
    /// questions, so the method only has to name the bytes it reads.
    fn text_intrinsic(
        &mut self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let text = self.text_of(value, span)?;
        let length = text.len();
        match intrinsic {
            IntrinsicOp::StrLen => Ok(ConstValue::Int {
                bits: u128::from(length),
                ty: self.env.types().uint_ty(UintTy::Usize),
            }),
            IntrinsicOp::StrIsCharBoundary => {
                let index = self.int_argument(&args[0], span)?;
                let boundary = if index > u128::from(length) {
                    false
                } else if index == u128::from(length) {
                    true
                } else {
                    let byte = self.text_byte(&text, index as u64, span)?;
                    byte & 0xc0 != 0x80
                };
                Ok(ConstValue::Bool(boundary))
            }
            IntrinsicOp::StrCharAt => {
                let index = self.int_argument(&args[0], span)?;
                if index >= u128::from(length) {
                    return Err(self.panic(STR_CHAR_AT_OUT_OF_BOUNDS.to_owned(), None, span));
                }
                let index = index as u64;
                let byte = self.text_byte(&text, index, span)?;
                if byte & 0xc0 == 0x80 {
                    return Err(self.panic(STR_CHAR_AT_NOT_BOUNDARY.to_owned(), None, span));
                }
                let bytes = self.text_bytes(&text, index, length - index, span)?;
                let text = String::from_utf8_lossy(&bytes);
                let character = text
                    .chars()
                    .next()
                    .ok_or_else(|| self.panic(STR_CHAR_AT_OUT_OF_BOUNDS.to_owned(), None, span))?;
                Ok(ConstValue::Char(character))
            }
            IntrinsicOp::StrSlice => {
                let start = self.int_argument(&args[0], span)?;
                let end = self.int_argument(&args[1], span)?;
                if start > end || end > u128::from(length) {
                    return Err(self.panic(
                        "a substring range must not exceed the string".to_owned(),
                        None,
                        span,
                    ));
                }
                self.substring(&text, start as u64, end as u64)
            }
            IntrinsicOp::StrAsBytes => self.byte_slice(&text, 0, length, span),
            other => Err(self.unsupported(format!("`{other:?}` in the string family"), span)),
        }
    }

    /// Names the bytes a string value spans.
    pub(crate) fn text_of(&self, value: &ConstValue, span: Span) -> Result<Text, VmError> {
        match value {
            ConstValue::Str { value, .. } => Ok(Text::Interned {
                value: *value,
                offset: 0,
                length: self.env.interner().resolve(*value).len() as u64,
            }),
            ConstValue::RawStr { value, .. } => Ok(Text::Interned {
                value: *value,
                offset: 0,
                length: self.env.interner().resolve(*value).len() as u64,
            }),
            ConstValue::RawStrData { value, offset, .. } => {
                let length = self.env.interner().resolve(*value).len() as u64;
                Ok(Text::Interned {
                    value: *value,
                    offset: *offset,
                    length: length.saturating_sub(*offset),
                })
            }
            // A `*str` over allocator-owned bytes is a byte range: the pointer's
            // metadata is its length.
            ConstValue::Slice {
                target,
                offset,
                length,
                ..
            }
            | ConstValue::RawSlice {
                target,
                offset,
                length,
                ..
            } => Ok(Text::Heap {
                target: *target,
                offset: *offset,
                length: *length,
            }),
            other => Err(self.shape_fault("string method", crate::store::shape(other), span)),
        }
    }

    /// Reads one byte of a string value.
    pub(crate) fn text_byte(&self, text: &Text, index: u64, span: Span) -> Result<u8, VmError> {
        Ok(self.text_bytes(text, index, 1, span)?[0])
    }

    /// Reads a byte range of a string value.
    pub(crate) fn text_bytes(
        &self,
        text: &Text,
        start: u64,
        length: u64,
        span: Span,
    ) -> Result<Vec<u8>, VmError> {
        match text {
            Text::Interned {
                value,
                offset,
                length: total,
            } => {
                let end = start.checked_add(length).ok_or_else(|| {
                    self.unsupported("a string range beyond the address space", span)
                })?;
                if end > *total {
                    return Err(self.fault(crate::error::FaultKind::InvalidPlace, span));
                }
                let bytes = self.env.interner().resolve(*value).as_bytes();
                let begin = (offset + start) as usize;
                Ok(bytes[begin..begin + length as usize].to_vec())
            }
            Text::Heap {
                target,
                offset,
                length: total,
            } => {
                let end = start.checked_add(length).ok_or_else(|| {
                    self.unsupported("a string range beyond the address space", span)
                })?;
                if end > *total {
                    return Err(self.fault(crate::error::FaultKind::InvalidPlace, span));
                }
                let base = self
                    .store
                    .heap_of(*target)
                    .ok_or_else(|| self.unsupported("a string view into a frame slot", span))?;
                let at = base.offset_by(byte_delta(offset + start));
                self.store
                    .heap()
                    .read(at, length)
                    .map(<[u8]>::to_vec)
                    .map_err(|fault| self.heap_fault(fault, span))
            }
        }
    }

    /// Returns the static cell that holds an interned literal's bytes.
    ///
    /// A literal is static data: no program allocation creates it and no program
    /// `dealloc` releases it. The first view that needs its bytes materializes one
    /// region, every later view reuses it, and the run releases those regions
    /// before it checks for leaks, because a leak is about what the program
    /// allocated.
    pub(crate) fn static_bytes(
        &mut self,
        value: Symbol,
        span: Span,
    ) -> Result<seal_interp::AllocId, VmError> {
        if let Some(id) = self.store.static_of(value) {
            return Ok(id);
        }
        let bytes = self.env.interner().resolve(value).as_bytes().to_vec();
        let length = bytes.len() as u64;
        let pointer = match self.store.heap_mut().allocate(length, 1) {
            Ok(pointer) => pointer,
            Err(fault) => return Err(self.heap_fault(fault, span)),
        };
        if let Err(fault) = self.store.heap_mut().write(pointer, &bytes) {
            return Err(self.heap_fault(fault, span));
        }
        let ty = self
            .env
            .types()
            .slice_ty(self.env.types().uint_ty(UintTy::U8));
        let id = self.store.push_heap(pointer, ty);
        self.store.push_static(value, id);
        Ok(id)
    }

    /// Builds the `*str` value a byte range of `text` names.
    pub(crate) fn substring(
        &self,
        text: &Text,
        start: u64,
        end: u64,
    ) -> Result<ConstValue, VmError> {
        match text {
            Text::Interned {
                value,
                offset,
                length,
            } => {
                let bytes = self.env.interner().resolve(*value).as_bytes();
                let begin = (offset + start) as usize;
                let slice_end = (offset + end).min(*length) as usize;
                let text = String::from_utf8_lossy(&bytes[begin..slice_end]).into_owned();
                let value = self.env.interner().intern(&text);
                Ok(ConstValue::Str {
                    value,
                    ty: self.env.types().str_ty(),
                })
            }
            Text::Heap { target, offset, .. } => Ok(ConstValue::Slice {
                target: *target,
                offset: offset + start,
                length: end - start,
                // A string view is a byte range, so its element is one byte.
                element: self.env.types().uint_ty(UintTy::U8),
            }),
        }
    }

    /// Builds the `*[u8]` value a byte range of `text` names.
    pub(crate) fn byte_slice(
        &mut self,
        text: &Text,
        start: u64,
        end: u64,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let element = self.env.types().uint_ty(UintTy::U8);
        Ok(match text {
            Text::Interned { value, offset, .. } => {
                let target = self.static_bytes(*value, span)?;
                ConstValue::Slice {
                    target,
                    offset: offset + start,
                    length: end - start,
                    element,
                }
            }
            Text::Heap { target, offset, .. } => ConstValue::Slice {
                target: *target,
                offset: offset + start,
                length: end - start,
                element,
            },
        })
    }

    /// Reads an integer argument.
    pub(crate) fn int_argument(&mut self, operand: &Operand, span: Span) -> Result<u128, VmError> {
        match self.read_operand(operand, span)? {
            ConstValue::Int { bits, .. } => Ok(bits),
            other => Err(self.shape_fault("integer argument", crate::store::shape(&other), span)),
        }
    }

    /// Reads a floating-point argument.
    pub(crate) fn float_argument(&mut self, operand: &Operand, span: Span) -> Result<f64, VmError> {
        match self.read_operand(operand, span)? {
            ConstValue::Float { bits, ty } => {
                let width = ops::float_width(self.env.types(), ty).ok_or_else(|| {
                    self.shape_fault("floating-point argument", "a non-float argument", span)
                })?;
                Ok(ops::float_value(bits, width))
            }
            other => {
                Err(self.shape_fault("floating-point argument", crate::store::shape(&other), span))
            }
        }
    }
}

/// A string value's bytes, wherever they live.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Text {
    /// An interned literal, or a range of one.
    Interned {
        /// The interned contents.
        value: Symbol,
        /// The byte offset inside the literal.
        offset: u64,
        /// The number of bytes from `offset`.
        length: u64,
    },
    /// A byte range in the heap.
    Heap {
        /// The cell holding the region.
        target: seal_interp::AllocId,
        /// The byte offset inside the region.
        offset: u64,
        /// The number of bytes from `offset`.
        length: u64,
    },
}

impl Text {
    /// Returns the number of bytes the value spans.
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Interned { length, .. } | Self::Heap { length, .. } => *length,
        }
    }
}

/// Applies one saturating integer operation.
fn saturating(intrinsic: IntrinsicOp, lhs: u128, rhs: u128, width: u32, signed: bool) -> u128 {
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
            ops::normalize_signed(minimum, width)
        } else if result > maximum {
            ops::normalize_signed(maximum, width)
        } else {
            ops::normalize_signed(result, width)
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
        result.min(maximum)
    }
}

/// Marks a place as read-only for the borrow checker of this module.
#[allow(dead_code)]
fn assert_unused(resolved: &Resolved) {
    let _ = resolved;
}

/// Converts a byte offset into the delta a pointer accepts.
pub(crate) fn byte_delta(offset: u64) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}
