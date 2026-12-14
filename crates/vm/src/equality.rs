//! Structural equality for `==` and `!=`.
//!
//! The language compares values, not addresses: aggregates field by field,
//! `*str` by its bytes, and `*[T]` by its elements. The interpreter holds typed
//! values rather than bytes, so the comparison walks the value tree and needs no
//! layout. The rules mirror code generation's `equality` module, including the
//! two that matter for correctness:
//!
//! - an enum compares its tag first and then only the active variant's fields,
//!   because the other variants hold no value;
//! - a thin reference has no equality (type checking rejects it), and comparing
//!   one here means an invariant broke, not that the program asked for an
//!   address comparison.

use seal_interp::ConstValue;
use seal_span::Span;
use seal_ty::TyKind;

use crate::error::{FaultKind, VmError};
use crate::interp::Machine;
use crate::store::shape;

impl Machine<'_> {
    /// Compares two values of the same type.
    pub(crate) fn values_equal(
        &self,
        lhs: &ConstValue,
        rhs: &ConstValue,
        span: Span,
    ) -> Result<bool, VmError> {
        match (lhs, rhs) {
            (ConstValue::Unit, ConstValue::Unit) => Ok(true),
            (ConstValue::Bool(left), ConstValue::Bool(right)) => Ok(left == right),
            (ConstValue::Char(left), ConstValue::Char(right)) => Ok(left == right),
            (ConstValue::Int { bits: left, .. }, ConstValue::Int { bits: right, .. }) => {
                Ok(left == right)
            }
            (ConstValue::Float { bits: left, ty }, ConstValue::Float { bits: right, .. }) => {
                let width = if matches!(
                    self.env.types().kind(*ty),
                    TyKind::Float(seal_ty::FloatTy::F32)
                ) {
                    32
                } else {
                    64
                };
                Ok(floats_equal(*left, *right, width))
            }
            (ConstValue::Tuple(left), ConstValue::Tuple(right))
            | (ConstValue::Array(left), ConstValue::Array(right)) => {
                self.sequence_equal(left, right, span)
            }
            (
                ConstValue::Struct {
                    adt: left_adt,
                    fields: left,
                    ..
                },
                ConstValue::Struct {
                    adt: right_adt,
                    fields: right,
                    ..
                },
            ) => {
                if left_adt != right_adt {
                    return Err(self.shape_mismatch("==", lhs, rhs, span));
                }
                self.fields_equal(left, right, span)
            }
            (
                ConstValue::Variant {
                    adt: left_adt,
                    variant: left_variant,
                    fields: left,
                    ..
                },
                ConstValue::Variant {
                    adt: right_adt,
                    variant: right_variant,
                    fields: right,
                    ..
                },
            ) => {
                if left_adt != right_adt {
                    return Err(self.shape_mismatch("==", lhs, rhs, span));
                }
                if left_variant != right_variant {
                    return Ok(false);
                }
                self.fields_equal(left, right, span)
            }
            (ConstValue::Str { value: left, .. }, ConstValue::Str { value: right, .. }) => Ok(self
                .env
                .interner()
                .resolve(*left)
                .as_bytes()
                .eq(self.env.interner().resolve(*right).as_bytes())),
            (ConstValue::Ref { .. }, ConstValue::Ref { .. })
            | (ConstValue::RawPtr { .. }, ConstValue::RawPtr { .. }) => {
                self.pointers_equal(lhs, rhs, span)
            }
            _ => Err(self.shape_mismatch("==", lhs, rhs, span)),
        }
    }

    /// Compares two aggregates' elements in order.
    fn sequence_equal(
        &self,
        left: &[ConstValue],
        right: &[ConstValue],
        span: Span,
    ) -> Result<bool, VmError> {
        if left.len() != right.len() {
            return Ok(false);
        }
        for (left, right) in left.iter().zip(right) {
            if !self.values_equal(left, right, span)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Compares two field lists by value, in declaration order.
    fn fields_equal(
        &self,
        left: &[(seal_def::DefId, ConstValue)],
        right: &[(seal_def::DefId, ConstValue)],
        span: Span,
    ) -> Result<bool, VmError> {
        if left.len() != right.len() {
            return Ok(false);
        }
        for ((left_field, left), (right_field, right)) in left.iter().zip(right) {
            if left_field != right_field {
                return Err(self.fault(
                    FaultKind::ValueShape {
                        operation: "==",
                        found: "two aggregates with different fields",
                    },
                    span,
                ));
            }
            if !self.values_equal(left, right, span)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Compares two references or raw pointers.
    ///
    /// A thin reference compares its pointee, `*str` and `*[T]` compare their
    /// contents, and a raw pointer compares its address, which is the equality
    /// the type declares.
    fn pointers_equal(
        &self,
        lhs: &ConstValue,
        rhs: &ConstValue,
        span: Span,
    ) -> Result<bool, VmError> {
        match (lhs, rhs) {
            (
                ConstValue::RawPtr {
                    target: left_target,
                    offset: left_offset,
                    ..
                },
                ConstValue::RawPtr {
                    target: right_target,
                    offset: right_offset,
                    ..
                },
            ) => Ok(left_target == right_target && left_offset == right_offset),
            (
                ConstValue::Ref {
                    pointee: left_pointee,
                    ..
                },
                ConstValue::Ref {
                    pointee: right_pointee,
                    ..
                },
            ) => {
                let thin = !matches!(
                    (
                        self.env.types().kind(*left_pointee),
                        self.env.types().kind(*right_pointee)
                    ),
                    (TyKind::Str, TyKind::Str) | (TyKind::Slice { .. }, TyKind::Slice { .. })
                );
                if thin {
                    return Err(self.fault(
                        FaultKind::ValueShape {
                            operation: "==",
                            found: "a thin reference",
                        },
                        span,
                    ));
                }
                let left = self.read_through(lhs, span)?;
                let right = self.read_through(rhs, span)?;
                self.values_equal(&left, &right, span)
            }
            _ => Err(self.shape_mismatch("==", lhs, rhs, span)),
        }
    }

    /// Reads the value a reference names.
    fn read_through(&self, value: &ConstValue, span: Span) -> Result<ConstValue, VmError> {
        let ConstValue::Ref { target, offset, .. } = value else {
            return Err(self.fault(
                FaultKind::ValueShape {
                    operation: "read through",
                    found: shape(value),
                },
                span,
            ));
        };
        if *offset != 0 {
            return Err(self.unsupported(
                "pointer with a nonzero byte offset (places are structural)",
                span,
            ));
        }
        Ok(self
            .store
            .read(*target)
            .map_err(|kind| self.fault(kind, span))?
            .clone())
    }

    /// Builds the fault for two values that do not have the same shape.
    fn shape_mismatch(
        &self,
        operation: &'static str,
        lhs: &ConstValue,
        rhs: &ConstValue,
        span: Span,
    ) -> VmError {
        self.fault(
            FaultKind::ValueShape {
                operation,
                found: if shape(lhs) == shape(rhs) {
                    shape(lhs)
                } else {
                    "two values of different shapes"
                },
            },
            span,
        )
    }
}

/// Compares two floating-point bit patterns at a width.
fn floats_equal(left: u64, right: u64, width: u32) -> bool {
    if width == 32 {
        f32::from_bits(left as u32) == f32::from_bits(right as u32)
    } else {
        f64::from_bits(left) == f64::from_bits(right)
    }
}
