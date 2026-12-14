//! Raw pointer methods.
//!
//! A pointer in this VM is a cell and a byte offset, never a host address, so
//! every operation here preserves provenance: `add` moves the offset inside one
//! region, `read` and `write` go through the same checked access the rest of the
//! interpreter uses, and `expose_addr` returns the deterministic encoding of the
//! cell rather than an address this process happened to choose.
//!
//! A pointer built from an integer is the one shape without storage: it carries
//! the integer and nothing else. Comparing it, hashing it into a value, and
//! reading its address all work, and any access through it is a fault, because
//! there is no region whose bounds could make the access valid.

use seal_interp::ConstValue;
use seal_methods::{IntrinsicOp, MethodDef};
use seal_mir::{IntrinsicReceiver, Operand};
use seal_span::Span;
use seal_ty::TyKind;

use crate::error::VmError;
use crate::interp::Machine;

impl Machine<'_> {
    /// Executes one raw-pointer method.
    pub(crate) fn pointer_intrinsic(
        &mut self,
        definition: MethodDef,
        receiver: &IntrinsicReceiver,
        args: &[Operand],
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let (value, receiver_ty) = self.intrinsic_receiver(receiver, span)?;
        let pointer_ty = match receiver_ty {
            Some(ty) => match self.kind(ty) {
                TyKind::RawPtr { pointee, .. } => Some(pointee),
                _ => None,
            },
            None => self.carried_pointee(&value),
        };
        match definition.intrinsic {
            IntrinsicOp::PtrIsNull => Ok(ConstValue::Bool(self.is_null_pointer(&value))),
            IntrinsicOp::PtrLen => self.pointer_length(&value, span),
            IntrinsicOp::PtrData => self.pointer_data(value, span),
            IntrinsicOp::PtrAddr | IntrinsicOp::PtrExposeAddr => {
                let (cell, offset) = self.pointer_location(&value, span)?;
                let address = self.expose_address(cell, offset);
                Ok(ConstValue::Int {
                    bits: u128::from(address),
                    ty: self.env.types().uint_ty(seal_ty::UintTy::Usize),
                })
            }
            IntrinsicOp::PtrWithAddr => {
                let address = self.int_argument(&args[0], span)?;
                let (cell, _) = self.pointer_location(&value, span)?;
                let base = self.pointer_address(cell, 0);
                let address = u64::try_from(address).map_err(|_| {
                    self.shape_fault(
                        "pointer address",
                        "an address beyond the address space",
                        span,
                    )
                })?;
                let offset = address.checked_sub(base).ok_or_else(|| {
                    self.fault(
                        crate::error::FaultKind::ValueShape {
                            operation: "with_addr",
                            found: "an address inside the provenance base",
                        },
                        span,
                    )
                })?;
                Ok(self.pointer_at(&value, cell, offset, span)?)
            }
            IntrinsicOp::PtrWithLen => {
                let length = self.int_argument(&args[0], span)?;
                let length = u64::try_from(length).map_err(|_| {
                    self.shape_fault("slice length", "a length beyond the address space", span)
                })?;
                match value {
                    ConstValue::RawPtr {
                        target,
                        offset,
                        pointee,
                        mutable,
                    } => Ok(ConstValue::RawSlice {
                        target,
                        offset,
                        length,
                        element: pointee,
                        mutable,
                    }),
                    other => Err(self.shape_fault("with_len", crate::store::shape(&other), span)),
                }
            }
            IntrinsicOp::PtrAsStr => match value {
                // A string view and a byte slice are the same fat pointer in this
                // value model: a byte range with its length as metadata.
                ConstValue::Slice { .. } | ConstValue::RawSlice { .. } => Ok(value),
                other => Err(self.shape_fault("as_str", crate::store::shape(&other), span)),
            },
            IntrinsicOp::PtrAdd
            | IntrinsicOp::PtrSub
            | IntrinsicOp::PtrOffset
            | IntrinsicOp::PtrByteAdd
            | IntrinsicOp::PtrByteOffset
            | IntrinsicOp::PtrWrappingAdd
            | IntrinsicOp::PtrWrappingSub
            | IntrinsicOp::PtrWrappingOffset => {
                self.pointer_offset(definition.intrinsic, &value, &args[0], pointer_ty, span)
            }
            IntrinsicOp::PtrOffsetFrom => {
                let other = self.read_operand(&args[0], span)?;
                self.pointer_offset_from(&value, &other, pointer_ty, span)
            }
            IntrinsicOp::PtrRead | IntrinsicOp::PtrReadUnaligned => {
                let (cell, offset) = self.pointer_location(&value, span)?;
                let pointee = self.pointee_of(&value, span)?;
                let place = self.place_at(cell, offset, pointee, span)?;
                self.read_resolved(&place, span)
            }
            IntrinsicOp::PtrWrite | IntrinsicOp::PtrWriteUnaligned => {
                let (cell, offset) = self.pointer_location(&value, span)?;
                let pointee = self.pointee_of(&value, span)?;
                let place = self.place_at(cell, offset, pointee, span)?;
                let stored = self.read_operand(&args[0], span)?;
                self.write_resolved(&place, stored, span)?;
                Ok(ConstValue::Unit)
            }
            IntrinsicOp::PtrCopy | IntrinsicOp::PtrCopyNonOverlapping => {
                let source = self.read_operand(&args[0], span)?;
                let count = self.int_argument(&args[1], span)?;
                self.pointer_copy(&value, &source, count, span)
            }
            other => Err(self.unsupported(format!("`{other:?}` in the raw-pointer family"), span)),
        }
    }

    /// Reports whether a pointer's address is zero.
    fn is_null_pointer(&self, value: &ConstValue) -> bool {
        match value {
            ConstValue::RawPtr { target, offset, .. }
            | ConstValue::RawSlice { target, offset, .. }
            | ConstValue::Ref { target, offset, .. }
            | ConstValue::Slice { target, offset, .. }
            | ConstValue::RawDyn {
                data: target,
                data_offset: offset,
                ..
            }
            | ConstValue::Dyn {
                data: target,
                data_offset: offset,
                ..
            } => self.pointer_address(*target, *offset) == 0,
            ConstValue::RawStr { value, mutable }
            | ConstValue::RawStrData { value, mutable, .. } => {
                let _ = (value, mutable);
                false
            }
            ConstValue::Int { bits, .. } => *bits == 0,
            _ => false,
        }
    }

    /// Returns the length a fat pointer carries as metadata.
    fn pointer_length(&self, value: &ConstValue, span: Span) -> Result<ConstValue, VmError> {
        let length = match value {
            ConstValue::RawSlice { length, .. } | ConstValue::Slice { length, .. } => *length,
            ConstValue::RawStr { value, .. } | ConstValue::Str { value, .. } => {
                self.env.interner().resolve(*value).len() as u64
            }
            ConstValue::RawStrData { value, offset, .. } => self
                .env
                .interner()
                .resolve(*value)
                .len()
                .saturating_sub(usize::try_from(*offset).unwrap_or(usize::MAX))
                as u64,
            other => {
                return Err(self.shape_fault("pointer length", crate::store::shape(other), span));
            }
        };
        Ok(ConstValue::Int {
            bits: u128::from(length),
            ty: self.env.types().uint_ty(seal_ty::UintTy::Usize),
        })
    }

    /// Strips the metadata word from a fat pointer.
    fn pointer_data(&self, value: ConstValue, span: Span) -> Result<ConstValue, VmError> {
        Ok(match value {
            ConstValue::RawSlice {
                target,
                offset,
                element,
                mutable,
                ..
            } => ConstValue::RawPtr {
                target,
                offset,
                pointee: element,
                mutable,
            },
            ConstValue::Slice {
                target,
                offset,
                element,
                ..
            } => ConstValue::RawPtr {
                target,
                offset,
                pointee: element,
                mutable: false,
            },
            ConstValue::RawDyn {
                data,
                data_offset,
                concrete,
                mutable,
                ..
            } => ConstValue::RawPtr {
                target: data,
                offset: data_offset,
                pointee: concrete,
                mutable,
            },
            ConstValue::Dyn {
                data,
                data_offset,
                concrete,
                ..
            } => ConstValue::RawPtr {
                target: data,
                offset: data_offset,
                pointee: concrete,
                mutable: false,
            },
            ConstValue::Ref {
                target,
                offset,
                pointee,
                kind,
            } => ConstValue::RawPtr {
                target,
                offset,
                pointee,
                mutable: kind == seal_ty::RefKind::Exclusive,
            },
            ConstValue::RawStr { value, mutable } => ConstValue::RawStrData {
                value,
                offset: 0,
                mutable,
            },
            ConstValue::RawStrData { .. } | ConstValue::RawPtr { .. } => value,
            other => {
                return Err(self.shape_fault("data", crate::store::shape(&other), span));
            }
        })
    }

    /// Returns the cell and offset a pointer value names.
    pub(crate) fn pointer_location(
        &self,
        value: &ConstValue,
        span: Span,
    ) -> Result<(seal_interp::AllocId, u64), VmError> {
        match value {
            ConstValue::RawPtr { target, offset, .. }
            | ConstValue::RawSlice { target, offset, .. }
            | ConstValue::Ref { target, offset, .. }
            | ConstValue::Slice { target, offset, .. } => Ok((*target, *offset)),
            ConstValue::RawDyn {
                data, data_offset, ..
            }
            | ConstValue::Dyn {
                data, data_offset, ..
            } => Ok((*data, *data_offset)),
            other => Err(self.shape_fault("pointer", crate::store::shape(other), span)),
        }
    }

    /// Returns the pointee type a pointer value names.
    fn pointee_of(&self, value: &ConstValue, span: Span) -> Result<seal_ty::TyId, VmError> {
        match value {
            ConstValue::RawPtr { pointee, .. } | ConstValue::Ref { pointee, .. } => Ok(*pointee),
            ConstValue::RawSlice { element, .. } | ConstValue::Slice { element, .. } => {
                Ok(self.env.types().slice_ty(*element))
            }
            ConstValue::RawDyn { concrete, .. } | ConstValue::Dyn { concrete, .. } => Ok(*concrete),
            other => Err(self.shape_fault("pointer pointee", crate::store::shape(other), span)),
        }
    }

    /// Returns a pointer's address and remembers what storage it names.
    ///
    /// Exposing an address is the documented way to keep provenance through an
    /// integer: the integer the program receives can be cast back to the same
    /// storage, which is what `Box::drop` does to reach the allocator.
    pub(crate) fn expose_address(&mut self, cell: seal_interp::AllocId, offset: u64) -> u64 {
        let address = self.pointer_address(cell, offset);
        self.store.record_address(address, cell, offset);
        address
    }

    /// Returns the integer address of a pointer.
    ///
    /// A pointer with no storage reports the address the program built it from.
    /// Every other pointer reports its cell and offset, which is stable across
    /// runs because cells are numbered in allocation order.
    pub(crate) fn pointer_address(&self, cell: seal_interp::AllocId, offset: u64) -> u64 {
        match self.store.address_of(cell) {
            Some(address) => address.wrapping_add(offset),
            None => (u64::from(cell.index()) << 32) | (offset & 0xffff_ffff),
        }
    }

    /// Rebuilds a pointer value at another offset of the same cell.
    fn pointer_at(
        &self,
        value: &ConstValue,
        cell: seal_interp::AllocId,
        offset: u64,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        Ok(match value {
            ConstValue::RawPtr {
                pointee, mutable, ..
            } => ConstValue::RawPtr {
                target: cell,
                offset,
                pointee: *pointee,
                mutable: *mutable,
            },
            ConstValue::RawSlice {
                length,
                element,
                mutable,
                ..
            } => ConstValue::RawSlice {
                target: cell,
                offset,
                length: *length,
                element: *element,
                mutable: *mutable,
            },
            ConstValue::Ref { pointee, kind, .. } => ConstValue::Ref {
                target: cell,
                offset,
                pointee: *pointee,
                kind: *kind,
            },
            ConstValue::Slice {
                length, element, ..
            } => ConstValue::Slice {
                target: cell,
                offset,
                length: *length,
                element: *element,
            },
            ConstValue::RawDyn {
                concrete,
                trait_ref,
                mutable,
                ..
            } => ConstValue::RawDyn {
                data: cell,
                data_offset: offset,
                concrete: *concrete,
                trait_ref: *trait_ref,
                mutable: *mutable,
            },
            ConstValue::Dyn {
                concrete,
                trait_ref,
                ..
            } => ConstValue::Dyn {
                data: cell,
                data_offset: offset,
                concrete: *concrete,
                trait_ref: *trait_ref,
            },
            other => {
                return Err(self.shape_fault("pointer offset", crate::store::shape(other), span));
            }
        })
    }

    /// Advances or retreats a pointer.
    fn pointer_offset(
        &mut self,
        intrinsic: IntrinsicOp,
        value: &ConstValue,
        operand: &Operand,
        pointee: Option<seal_ty::TyId>,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let amount = self.signed_argument(operand, span)?;
        let amount = if matches!(intrinsic, IntrinsicOp::PtrSub | IntrinsicOp::PtrWrappingSub) {
            -amount
        } else {
            amount
        };
        let bytewise = matches!(
            intrinsic,
            IntrinsicOp::PtrByteAdd | IntrinsicOp::PtrByteOffset
        );
        let checked = matches!(
            intrinsic,
            IntrinsicOp::PtrAdd
                | IntrinsicOp::PtrSub
                | IntrinsicOp::PtrOffset
                | IntrinsicOp::PtrByteAdd
                | IntrinsicOp::PtrByteOffset
        );
        // A byte-range pointer moves by bytes; a typed one moves by its pointee.
        if let ConstValue::RawStrData {
            value,
            offset,
            mutable,
        } = value
        {
            let length = self.env.interner().resolve(*value).len() as i128;
            let next = i128::from(*offset).wrapping_add(amount);
            if checked && (next < 0 || next > length) {
                return Err(self.fault(
                    crate::error::FaultKind::ValueShape {
                        operation: "pointer offset",
                        found: "a byte offset outside the string",
                    },
                    span,
                ));
            }
            return Ok(ConstValue::RawStrData {
                value: *value,
                offset: u64::try_from(next).unwrap_or(u64::MAX),
                mutable: *mutable,
            });
        }
        let stride = match value {
            ConstValue::RawSlice { element, .. } | ConstValue::Slice { element, .. } => {
                self.size_of_ty(*element, span)?
            }
            ConstValue::RawDyn { concrete, .. } | ConstValue::Dyn { concrete, .. } => {
                self.size_of_ty(*concrete, span)?
            }
            _ => match pointee {
                Some(pointee) => self.size_of_ty(pointee, span)?,
                None => 1,
            },
        };
        let stride = if bytewise { 1 } else { stride };
        let delta = amount.wrapping_mul(i128::from(stride));
        let (cell, offset) = self.pointer_location(value, span)?;
        let next = i128::from(offset).wrapping_add(delta);
        if checked {
            let limit = i128::from(self.region_size(cell, span)?);
            if next < 0 || next > limit {
                return Err(self.fault(
                    crate::error::FaultKind::ValueShape {
                        operation: "pointer offset",
                        found: "an offset outside the allocation",
                    },
                    span,
                ));
            }
        }
        let next = u64::try_from(next).unwrap_or(u64::MAX);
        self.pointer_at(value, cell, next, span)
    }

    /// Returns the byte distance between two pointers, in elements.
    fn pointer_offset_from(
        &mut self,
        value: &ConstValue,
        other: &ConstValue,
        pointee: Option<seal_ty::TyId>,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let (left_cell, left) = self.pointer_location(value, span)?;
        let (right_cell, right) = self.pointer_location(other, span)?;
        let stride = match pointee {
            Some(pointee) => self.size_of_ty(pointee, span)?,
            None => 1,
        };
        // Two pointers have a distance only when they name the same storage. An
        // address built from an integer names no storage, but its address is
        // still an integer, so two of them subtract like the integers they are.
        let (left, right) = match (
            self.store.address_of(left_cell),
            self.store.address_of(right_cell),
        ) {
            (Some(_), Some(_)) => (
                self.pointer_address(left_cell, left),
                self.pointer_address(right_cell, right),
            ),
            _ if left_cell == right_cell => (left, right),
            _ => {
                return Err(self.fault(
                    crate::error::FaultKind::ValueShape {
                        operation: "offset_from",
                        found: "pointers into different allocations",
                    },
                    span,
                ));
            }
        };
        let distance = if stride == 0 {
            0
        } else {
            (i128::from(left) - i128::from(right)) / i128::from(stride)
        };
        Ok(ConstValue::Int {
            bits: distance as u128,
            ty: self.env.types().int_ty(seal_ty::IntTy::Isize),
        })
    }

    /// Copies `count` elements from `source` to the receiver's address.
    fn pointer_copy(
        &mut self,
        value: &ConstValue,
        source: &ConstValue,
        count: u128,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let pointee = self.pointee_of(value, span)?;
        let (source_cell, source_offset) = self.pointer_location(source, span)?;
        let (target_cell, target_offset) = self.pointer_location(value, span)?;
        let stride = self.size_of_ty(pointee, span)?;
        let count = usize::try_from(count).map_err(|_| {
            self.shape_fault("copy", "an element count beyond the address space", span)
        })?;
        for index in 0..count {
            let delta = (index as u64).checked_mul(stride).ok_or_else(|| {
                self.shape_fault("copy", "a range beyond the address space", span)
            })?;
            let from = self.place_at(source_cell, source_offset + delta, pointee, span)?;
            let element = self.read_resolved(&from, span)?;
            let to = self.place_at(target_cell, target_offset + delta, pointee, span)?;
            self.write_resolved(&to, element, span)?;
        }
        Ok(ConstValue::Unit)
    }

    /// Returns the size of the storage a pointer's cell names.
    fn region_size(&self, cell: seal_interp::AllocId, span: Span) -> Result<u64, VmError> {
        if self.store.address_of(cell).is_some() {
            // An address has no region, so no arithmetic on it can leave one.
            return Ok(u64::MAX);
        }
        if let Some(base) = self.store.heap_of(cell) {
            return self
                .store
                .heap()
                .size_of(base)
                .map_err(|fault| self.heap_fault(fault, span));
        }
        let ty = self
            .store
            .ty(cell)
            .ok_or_else(|| self.fault(crate::error::FaultKind::InvalidPlace, span))?;
        self.size_of_ty(ty, span)
    }

    /// Reads a signed integer argument.
    fn signed_argument(&mut self, operand: &Operand, span: Span) -> Result<i128, VmError> {
        let value = self.read_operand(operand, span)?;
        let ConstValue::Int { bits, ty } = value else {
            return Err(self.shape_fault("pointer count", crate::store::shape(&value), span));
        };
        let (width, signed) = crate::ops::int_info(self.env.types(), self.pointer_width, ty)
            .ok_or_else(|| self.shape_fault("pointer count", "a non-integer count", span))?;
        Ok(if signed {
            crate::ops::sign_extend(bits, width)
        } else {
            bits as i128
        })
    }
}
