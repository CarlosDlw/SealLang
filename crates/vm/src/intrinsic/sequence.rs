//! Array and slice methods.
//!
//! An array is a value with a known length, so indexing it is a structural
//! projection. A slice is a fat pointer: a cell, a byte offset, and a length, so
//! indexing it is a byte access through the same checked heap. Both reach the
//! element through one [`Sequence`], which is why `swap` does not care which one
//! it was given.

use seal_interp::{AllocId, ConstValue};
use seal_methods::{IntrinsicOp, MethodDef};
use seal_mir::{IntrinsicReceiver, Operand};
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use crate::error::VmError;
use crate::interp::Machine;
use crate::place::Resolved;

/// One array or slice, seen as a run of elements.
enum Sequence {
    /// An array value, reached by a place.
    Array {
        /// The array's place.
        place: Resolved,
        /// The element type.
        element: TyId,
        /// The number of elements.
        length: u64,
    },
    /// A slice fat pointer.
    Slice {
        /// The cell the pointer names.
        target: AllocId,
        /// The byte offset of the first element.
        offset: u64,
        /// The element type.
        element: TyId,
        /// The number of elements.
        length: u64,
    },
}

impl Sequence {
    /// Returns the number of elements.
    fn length(&self) -> u64 {
        match self {
            Self::Array { length, .. } | Self::Slice { length, .. } => *length,
        }
    }

    /// Returns the element type.
    fn element(&self) -> TyId {
        match self {
            Self::Array { element, .. } | Self::Slice { element, .. } => *element,
        }
    }
}

impl Machine<'_> {
    /// Executes one array or slice method.
    pub(crate) fn sequence_intrinsic(
        &mut self,
        definition: MethodDef,
        receiver: &IntrinsicReceiver,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let sequence = self.sequence(receiver, span)?;
        match definition.intrinsic {
            IntrinsicOp::Len => Ok(ConstValue::Int {
                bits: u128::from(sequence.length()),
                ty: self.env.types().uint_ty(seal_ty::UintTy::Usize),
            }),
            IntrinsicOp::IsEmpty => Ok(ConstValue::Bool(sequence.length() == 0)),
            IntrinsicOp::Swap => {
                let first = self.index_argument(&args[0], span)?;
                let second = self.index_argument(&args[1], span)?;
                let first_value = self.read_element(&sequence, first, span)?;
                let second_value = self.read_element(&sequence, second, span)?;
                self.write_element(&sequence, first, second_value, span)?;
                self.write_element(&sequence, second, first_value, span)?;
                Ok(ConstValue::Unit)
            }
            IntrinsicOp::Reverse => {
                let length = sequence.length();
                for index in 0..length / 2 {
                    let mirror = length - 1 - index;
                    let first = self.read_element(&sequence, index, span)?;
                    let second = self.read_element(&sequence, mirror, span)?;
                    self.write_element(&sequence, index, second, span)?;
                    self.write_element(&sequence, mirror, first, span)?;
                }
                Ok(ConstValue::Unit)
            }
            IntrinsicOp::Fill => {
                let value = self.read_operand(&args[0], span)?;
                for index in 0..sequence.length() {
                    self.write_element(&sequence, index, value.clone(), span)?;
                }
                Ok(ConstValue::Unit)
            }
            other => {
                Err(self.unsupported(format!("`{other:?}` in the array and slice family"), span))
            }
        }
    }

    /// Resolves the receiver to the run of elements a method operates on.
    fn sequence(&mut self, receiver: &IntrinsicReceiver, span: Span) -> Result<Sequence, VmError> {
        match receiver {
            IntrinsicReceiver::Place(place) => {
                let mut resolved = self.resolve_place(place, span)?;
                // A shared or exclusive slice reference arrives as its fat pointer
                // value, not as the place behind it.
                if let TyKind::Ref { pointee, .. } = self.kind(resolved.ty())
                    && matches!(self.kind(pointee), TyKind::Slice { .. })
                {
                    let value = self.read_resolved(&resolved, span)?;
                    return self.slice_value(value, span);
                }
                match self.kind(resolved.ty()) {
                    TyKind::Array { element, length } => {
                        let Some(length) = self.env.types().const_to_u64(length) else {
                            return Err(self.unsupported("array length is not concrete", span));
                        };
                        Ok(Sequence::Array {
                            place: resolved,
                            element,
                            length,
                        })
                    }
                    // A slice value in a local is still a fat pointer.
                    _ => {
                        let value = self.read_resolved(&resolved, span)?;
                        let _ = &mut resolved;
                        self.slice_value(value, span)
                    }
                }
            }
            IntrinsicReceiver::Value(operand) => {
                let value = self.read_operand(operand, span)?;
                self.slice_value(value, span)
            }
        }
    }

    /// Turns a fat pointer value into a slice sequence.
    fn slice_value(&self, value: ConstValue, span: Span) -> Result<Sequence, VmError> {
        match value {
            ConstValue::Slice {
                target,
                offset,
                length,
                element,
            }
            | ConstValue::RawSlice {
                target,
                offset,
                length,
                element,
                ..
            } => Ok(Sequence::Slice {
                target,
                offset,
                element,
                length,
            }),
            other => Err(self.shape_fault("slice method", crate::store::shape(&other), span)),
        }
    }

    /// Resolves the place one element occupies.
    fn element_of(&self, sequence: &Sequence, index: u64, span: Span) -> Result<Resolved, VmError> {
        let length = sequence.length();
        if index >= length {
            return Err(self.fault(
                crate::error::FaultKind::Projection {
                    projection: "index",
                },
                span,
            ));
        }
        let element = sequence.element();
        match sequence {
            Sequence::Array { place, .. } => self.element_place(place, index, element, span),
            Sequence::Slice { target, offset, .. } => {
                self.slice_element(*target, *offset, index, element, span)
            }
        }
    }

    /// Reads one element.
    fn read_element(
        &mut self,
        sequence: &Sequence,
        index: u64,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let place = self.element_of(sequence, index, span)?;
        self.read_resolved(&place, span)
    }

    /// Writes one element.
    fn write_element(
        &mut self,
        sequence: &Sequence,
        index: u64,
        value: ConstValue,
        span: Span,
    ) -> Result<(), VmError> {
        let place = self.element_of(sequence, index, span)?;
        self.write_resolved(&place, value, span)
    }

    /// Reads an element index argument.
    fn index_argument(&mut self, operand: &Operand, span: Span) -> Result<u64, VmError> {
        let index = self.int_argument(operand, span)?;
        u64::try_from(index)
            .map_err(|_| self.shape_fault("index", "an index beyond the address space", span))
    }
}
