//! Scalar semantics for the VM.
//!
//! These rules are the language's, and the language's are `seal-codegen`'s:
//! integer arithmetic wraps, shifts mask their amount, casts truncate, and a
//! signed division by negative one overflows. A macro and the same expression at
//! run time must produce the same bits, so this module mirrors
//! `seal-const-eval`'s rules exactly; the two will share one implementation once
//! constant evaluation adopts the VM's scalar entry points.

use seal_interp::ConstValue;
use seal_mir::{BinOp, UnOp};
use seal_ty::{CastKind, FloatTy, IntTy, NumericCastKind, TyId, TyKind, TypeView, UintTy};

/// Why a scalar operation did not produce a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpError {
    /// An integer division by zero.
    DivisionByZero,
    /// An integer remainder by zero.
    RemainderByZero,
    /// The most negative signed value divided by negative one.
    SignedOverflow,
    /// The operation is not implemented for this value shape.
    Unsupported(&'static str),
    /// The operation received a value of the wrong shape.
    Shape {
        /// The operation.
        operation: &'static str,
        /// The shape that arrived.
        found: &'static str,
    },
}

/// The width and signedness of an integer type.
pub(crate) fn int_info(tcx: &dyn TypeView, pointer_width: u8, ty: TyId) -> Option<(u32, bool)> {
    match tcx.kind(ty) {
        TyKind::Int(int) => Some((int_width(int, pointer_width), true)),
        TyKind::Uint(uint) => Some((uint_width(uint, pointer_width), false)),
        _ => None,
    }
}

fn int_width(int: IntTy, pointer_width: u8) -> u32 {
    int.bits().map_or(u32::from(pointer_width), u32::from)
}

fn uint_width(uint: UintTy, pointer_width: u8) -> u32 {
    uint.bits().map_or(u32::from(pointer_width), u32::from)
}

/// The width of a floating-point type.
pub(crate) fn float_width(tcx: &dyn TypeView, ty: TyId) -> Option<u32> {
    match tcx.kind(ty) {
        TyKind::Float(FloatTy::F32) => Some(32),
        TyKind::Float(FloatTy::F64) => Some(64),
        _ => None,
    }
}

/// Truncates `value` to `bits` significant bits.
pub(crate) fn truncate(value: u128, bits: u32) -> u128 {
    if bits >= 128 {
        value
    } else {
        value & ((1u128 << bits) - 1)
    }
}

/// Reinterprets the low `bits` of `value` as a signed number.
pub(crate) fn sign_extend(value: u128, bits: u32) -> i128 {
    if bits >= 128 {
        value as i128
    } else {
        let shift = 128 - bits;
        ((value << shift) as i128) >> shift
    }
}

/// Truncates `value` to `bits` and keeps it as two's complement bits.
pub(crate) fn normalize_signed(value: i128, bits: u32) -> u128 {
    truncate(value as u128, bits)
}

fn signed_min(bits: u32) -> i128 {
    if bits >= 128 {
        i128::MIN
    } else {
        -(1i128 << (bits - 1))
    }
}

pub(crate) fn float_value(bits: u64, width: u32) -> f64 {
    if width == 32 {
        f64::from(f32::from_bits(bits as u32))
    } else {
        f64::from_bits(bits)
    }
}

pub(crate) fn float_bits(value: f64, width: u32) -> u64 {
    if width == 32 {
        u64::from((value as f32).to_bits())
    } else {
        value.to_bits()
    }
}

/// Applies a binary operator to two values of the same type.
pub(crate) fn binary(
    tcx: &dyn TypeView,
    pointer_width: u8,
    op: BinOp,
    lhs: ConstValue,
    rhs: ConstValue,
) -> Result<ConstValue, OpError> {
    match (&lhs, &rhs) {
        (
            ConstValue::Int {
                bits: left_bits,
                ty,
            },
            ConstValue::Int {
                bits: right_bits, ..
            },
        ) => {
            let (bits, signed) = int_info(tcx, pointer_width, *ty).ok_or(OpError::Shape {
                operation: op.as_str(),
                found: "a non-integer type",
            })?;
            int_binary(op, *left_bits, *right_bits, bits, signed, *ty)
        }
        (
            ConstValue::Float {
                bits: left_bits,
                ty,
            },
            ConstValue::Float {
                bits: right_bits, ..
            },
        ) => {
            let width = float_width(tcx, *ty).ok_or(OpError::Shape {
                operation: op.as_str(),
                found: "a non-float type",
            })?;
            float_binary(op, *left_bits, *right_bits, width, *ty)
        }
        (ConstValue::Bool(left), ConstValue::Bool(right)) => match op {
            BinOp::Eq => Ok(ConstValue::Bool(left == right)),
            BinOp::Ne => Ok(ConstValue::Bool(left != right)),
            BinOp::BitAnd => Ok(ConstValue::Bool(*left && *right)),
            BinOp::BitOr => Ok(ConstValue::Bool(*left || *right)),
            BinOp::BitXor => Ok(ConstValue::Bool(left ^ right)),
            other => Err(OpError::Shape {
                operation: other.as_str(),
                found: "a boolean",
            }),
        },
        (ConstValue::Char(left), ConstValue::Char(right)) => match op {
            BinOp::Eq => Ok(ConstValue::Bool(left == right)),
            BinOp::Ne => Ok(ConstValue::Bool(left != right)),
            BinOp::Lt => Ok(ConstValue::Bool(left < right)),
            BinOp::Gt => Ok(ConstValue::Bool(left > right)),
            BinOp::Le => Ok(ConstValue::Bool(left <= right)),
            BinOp::Ge => Ok(ConstValue::Bool(left >= right)),
            other => Err(OpError::Shape {
                operation: other.as_str(),
                found: "a character",
            }),
        },
        (ConstValue::Unit, ConstValue::Unit) => match op {
            BinOp::Eq => Ok(ConstValue::Bool(true)),
            BinOp::Ne => Ok(ConstValue::Bool(false)),
            other => Err(OpError::Shape {
                operation: other.as_str(),
                found: "unit",
            }),
        },
        (left, _) => Err(OpError::Shape {
            operation: op.as_str(),
            found: crate::store::shape(left),
        }),
    }
}

fn int_binary(
    op: BinOp,
    lhs: u128,
    rhs: u128,
    bits: u32,
    signed: bool,
    ty: TyId,
) -> Result<ConstValue, OpError> {
    let bits_out = match op {
        BinOp::Add => truncate(lhs.wrapping_add(rhs), bits),
        BinOp::Sub => truncate(lhs.wrapping_sub(rhs), bits),
        BinOp::Mul => truncate(lhs.wrapping_mul(rhs), bits),
        BinOp::Div => {
            if rhs == 0 {
                return Err(OpError::DivisionByZero);
            }
            if signed {
                let lhs = sign_extend(lhs, bits);
                let rhs = sign_extend(rhs, bits);
                if lhs == signed_min(bits) && rhs == -1 {
                    return Err(OpError::SignedOverflow);
                }
                normalize_signed(lhs / rhs, bits)
            } else {
                truncate(lhs / rhs, bits)
            }
        }
        BinOp::Rem => {
            if rhs == 0 {
                return Err(OpError::RemainderByZero);
            }
            if signed {
                let lhs = sign_extend(lhs, bits);
                let rhs = sign_extend(rhs, bits);
                if lhs == signed_min(bits) && rhs == -1 {
                    normalize_signed(0, bits)
                } else {
                    normalize_signed(lhs % rhs, bits)
                }
            } else {
                truncate(lhs % rhs, bits)
            }
        }
        BinOp::BitAnd => truncate(lhs & rhs, bits),
        BinOp::BitOr => truncate(lhs | rhs, bits),
        BinOp::BitXor => truncate(lhs ^ rhs, bits),
        BinOp::Shl => {
            let shift = (rhs & u128::from(bits.saturating_sub(1))) as u32;
            truncate(lhs << shift, bits)
        }
        BinOp::Shr => {
            let shift = (rhs & u128::from(bits.saturating_sub(1))) as u32;
            if signed {
                normalize_signed(sign_extend(lhs, bits) >> shift, bits)
            } else {
                truncate(lhs >> shift, bits)
            }
        }
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
            let result = int_compare(op, lhs, rhs, bits, signed);
            return Ok(ConstValue::Bool(result));
        }
    };
    Ok(ConstValue::Int { bits: bits_out, ty })
}

fn int_compare(op: BinOp, lhs: u128, rhs: u128, bits: u32, signed: bool) -> bool {
    let equal = lhs == rhs;
    if signed {
        let lhs = sign_extend(lhs, bits);
        let rhs = sign_extend(rhs, bits);
        match op {
            BinOp::Eq => equal,
            BinOp::Ne => !equal,
            BinOp::Lt => lhs < rhs,
            BinOp::Gt => lhs > rhs,
            BinOp::Le => lhs <= rhs,
            BinOp::Ge => lhs >= rhs,
            _ => false,
        }
    } else {
        match op {
            BinOp::Eq => equal,
            BinOp::Ne => !equal,
            BinOp::Lt => lhs < rhs,
            BinOp::Gt => lhs > rhs,
            BinOp::Le => lhs <= rhs,
            BinOp::Ge => lhs >= rhs,
            _ => false,
        }
    }
}

fn float_binary(
    op: BinOp,
    lhs: u64,
    rhs: u64,
    width: u32,
    ty: TyId,
) -> Result<ConstValue, OpError> {
    let lhs = float_value(lhs, width);
    let rhs = float_value(rhs, width);
    let bits = match op {
        BinOp::Add => float_bits(lhs + rhs, width),
        BinOp::Sub => float_bits(lhs - rhs, width),
        BinOp::Mul => float_bits(lhs * rhs, width),
        BinOp::Div => float_bits(lhs / rhs, width),
        BinOp::Rem => float_bits(lhs % rhs, width),
        BinOp::Eq => return Ok(ConstValue::Bool(lhs == rhs)),
        BinOp::Ne => return Ok(ConstValue::Bool(lhs != rhs)),
        BinOp::Lt => return Ok(ConstValue::Bool(lhs < rhs)),
        BinOp::Gt => return Ok(ConstValue::Bool(lhs > rhs)),
        BinOp::Le => return Ok(ConstValue::Bool(lhs <= rhs)),
        BinOp::Ge => return Ok(ConstValue::Bool(lhs >= rhs)),
        _ => {
            return Err(OpError::Shape {
                operation: op.as_str(),
                found: "a float",
            });
        }
    };
    Ok(ConstValue::Float { bits, ty })
}

/// Applies a unary operator to a value.
pub(crate) fn unary(
    tcx: &dyn TypeView,
    pointer_width: u8,
    op: UnOp,
    value: ConstValue,
) -> Result<ConstValue, OpError> {
    match (&value, op) {
        (ConstValue::Bool(flag), UnOp::Not) => Ok(ConstValue::Bool(!flag)),
        (ConstValue::Int { bits, ty }, UnOp::Neg | UnOp::BitNot) => {
            let (width, _) = int_info(tcx, pointer_width, *ty).ok_or(OpError::Shape {
                operation: op.as_str(),
                found: "a non-integer type",
            })?;
            let value = match op {
                UnOp::Neg => truncate(0u128.wrapping_sub(*bits), width),
                _ => truncate(!*bits, width),
            };
            Ok(ConstValue::Int {
                bits: value,
                ty: *ty,
            })
        }
        (ConstValue::Float { bits, ty }, UnOp::Neg) => {
            let width = float_width(tcx, *ty).ok_or(OpError::Shape {
                operation: op.as_str(),
                found: "a non-float type",
            })?;
            Ok(ConstValue::Float {
                bits: float_bits(-float_value(*bits, width), width),
                ty: *ty,
            })
        }
        (value, op) => Err(OpError::Shape {
            operation: op.as_str(),
            found: crate::store::shape(value),
        }),
    }
}

/// Converts a value with an explicit `as` cast.
pub(crate) fn cast(
    tcx: &dyn TypeView,
    pointer_width: u8,
    kind: CastKind,
    value: ConstValue,
    to_ty: TyId,
) -> Result<ConstValue, OpError> {
    match kind {
        CastKind::Numeric(numeric) => numeric_cast(tcx, pointer_width, numeric, value, to_ty),
        CastKind::RefToRaw { mutable } => {
            // The cast retargets what the pointer names, exactly as a raw-to-raw
            // cast does: `&record as *raw u8` addresses the same byte and reads a
            // byte there.
            let TyKind::RawPtr { pointee, .. } = tcx.kind(to_ty) else {
                return Err(OpError::Shape {
                    operation: "cast",
                    found: "a target that is not a raw pointer",
                });
            };
            match value {
                ConstValue::Ref { target, offset, .. } => Ok(ConstValue::RawPtr {
                    target,
                    offset,
                    pointee,
                    mutable,
                }),
                // A fat reference casts to the matching fat pointer: the metadata
                // does not change, only the permission to write.
                ConstValue::Slice {
                    target,
                    offset,
                    length,
                    ..
                } => match tcx.kind(pointee) {
                    TyKind::Slice { element } => Ok(ConstValue::RawSlice {
                        target,
                        offset,
                        length,
                        element,
                        mutable,
                    }),
                    _ => Err(OpError::Shape {
                        operation: "cast",
                        found: "a slice cast to a pointer that is not a slice",
                    }),
                },
                ConstValue::Str { value, .. } => Ok(ConstValue::RawStr { value, mutable }),
                ConstValue::Dyn {
                    data,
                    data_offset,
                    concrete,
                    trait_ref,
                } => Ok(ConstValue::RawDyn {
                    data,
                    data_offset,
                    concrete,
                    trait_ref,
                    mutable,
                }),
                other => Err(OpError::Shape {
                    operation: "cast",
                    found: crate::store::shape(&other),
                }),
            }
        }
        CastKind::RawToRaw => match value {
            // The cast retargets the pointee: the address is the same byte, and
            // the new type decides how a dereference reads it.
            ConstValue::RawPtr {
                target,
                offset,
                mutable,
                ..
            } => {
                let TyKind::RawPtr { pointee, .. } = tcx.kind(to_ty) else {
                    return Err(OpError::Shape {
                        operation: "cast",
                        found: "a target that is not a raw pointer",
                    });
                };
                Ok(ConstValue::RawPtr {
                    target,
                    offset,
                    pointee,
                    mutable,
                })
            }
            other => Err(OpError::Shape {
                operation: "cast",
                found: crate::store::shape(&other),
            }),
        },
        CastKind::RawToInt => Err(OpError::Unsupported(
            "pointer-to-integer cast (an address is not part of a value)",
        )),
        CastKind::IntToRaw => Err(OpError::Unsupported(
            "integer-to-pointer cast (an address is not part of a value)",
        )),
        CastKind::RawToRef => Err(OpError::Unsupported("raw pointer to reference cast")),
    }
}

fn numeric_cast(
    tcx: &dyn TypeView,
    pointer_width: u8,
    kind: NumericCastKind,
    value: ConstValue,
    to_ty: TyId,
) -> Result<ConstValue, OpError> {
    let shape = crate::store::shape(&value);
    match (kind, value) {
        (NumericCastKind::IntToInt, ConstValue::Int { bits, ty }) => {
            let (from_bits, from_signed) =
                int_info(tcx, pointer_width, ty).ok_or(OpError::Shape {
                    operation: "cast",
                    found: shape,
                })?;
            let (to_bits, _) = int_info(tcx, pointer_width, to_ty).ok_or(OpError::Shape {
                operation: "cast",
                found: shape,
            })?;
            let converted = if from_signed {
                normalize_signed(sign_extend(bits, from_bits), to_bits)
            } else {
                truncate(bits, to_bits)
            };
            Ok(ConstValue::Int {
                bits: converted,
                ty: to_ty,
            })
        }
        (NumericCastKind::IntToFloat, ConstValue::Int { bits, ty }) => {
            let (from_bits, from_signed) =
                int_info(tcx, pointer_width, ty).ok_or(OpError::Shape {
                    operation: "cast",
                    found: shape,
                })?;
            let to_bits = float_width(tcx, to_ty).ok_or(OpError::Shape {
                operation: "cast",
                found: shape,
            })?;
            let converted = if from_signed {
                sign_extend(bits, from_bits) as f64
            } else {
                bits as f64
            };
            Ok(ConstValue::Float {
                bits: float_bits(converted, to_bits),
                ty: to_ty,
            })
        }
        (NumericCastKind::FloatToInt, ConstValue::Float { bits, ty }) => {
            let from_bits = float_width(tcx, ty).ok_or(OpError::Shape {
                operation: "cast",
                found: shape,
            })?;
            let (to_bits, to_signed) =
                int_info(tcx, pointer_width, to_ty).ok_or(OpError::Shape {
                    operation: "cast",
                    found: shape,
                })?;
            let value = float_value(bits, from_bits);
            let converted: u128 = if value.is_nan() {
                0
            } else {
                let truncated = value.trunc();
                if to_signed {
                    if to_bits >= 128 {
                        truncated as i128 as u128
                    } else {
                        let limit = 1i128 << (to_bits - 1);
                        truncated.clamp(-(limit as f64), (limit - 1) as f64) as i128 as u128
                    }
                } else if to_bits >= 128 {
                    truncated as u128
                } else {
                    let max = ((1u128 << to_bits) - 1) as f64;
                    truncated.clamp(0.0, max) as u128
                }
            };
            Ok(ConstValue::Int {
                bits: truncate(converted, to_bits),
                ty: to_ty,
            })
        }
        (NumericCastKind::FloatToFloat, ConstValue::Float { bits, ty }) => {
            let from_bits = float_width(tcx, ty).ok_or(OpError::Shape {
                operation: "cast",
                found: shape,
            })?;
            let to_bits = float_width(tcx, to_ty).ok_or(OpError::Shape {
                operation: "cast",
                found: shape,
            })?;
            Ok(ConstValue::Float {
                bits: float_bits(float_value(bits, from_bits), to_bits),
                ty: to_ty,
            })
        }
        (_, value) => Err(OpError::Shape {
            operation: "cast",
            found: crate::store::shape(&value),
        }),
    }
}
