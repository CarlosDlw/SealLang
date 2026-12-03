//! Integer and pointer conversions.
//!
//! The language lets an integer become a pointer inside `unsafe`, and
//! `Vec::dangling` uses exactly that to build an empty vector's aligned
//! non-null pointer. The VM keeps the number the program asked for and records
//! it as an address with no storage: comparing it, reading it back, and passing
//! it around all work, while any access through it is a fault. An address is
//! never a host address, so a macro cannot observe where this process put
//! anything.

use seal_interp::ConstValue;
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use crate::error::VmError;
use crate::interp::Machine;

impl Machine<'_> {
    /// Converts an integer into a raw pointer.
    pub(crate) fn integer_pointer(
        &mut self,
        value: ConstValue,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let ConstValue::Int { bits, .. } = value else {
            return Err(self.shape_fault(
                "integer-to-pointer cast",
                crate::store::shape(&value),
                span,
            ));
        };
        let TyKind::RawPtr { kind, pointee } = self.kind(ty) else {
            return Err(self.shape_fault(
                "integer-to-pointer cast",
                "a target that is not a raw pointer",
                span,
            ));
        };
        let address = width_mask(bits, self.pointer_width);
        // An address the program exposed still knows its storage, so casting it
        // back names the region it came from. Any other integer invents an
        // address that names nothing.
        let (target, offset) = match self.store.reclaim(address) {
            Some((cell, offset)) => (cell, offset),
            None => (self.store.address(address), 0),
        };
        Ok(ConstValue::RawPtr {
            target,
            offset,
            pointee,
            mutable: matches!(kind, seal_ty::RawPtrKind::Mut),
        })
    }

    /// Converts a pointer into an integer.
    pub(crate) fn pointer_integer(
        &mut self,
        value: ConstValue,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        // A code address names an instance, and an instance has no byte address:
        // it is a cell in the store, so its integer is its cell number.
        let (cell, offset) = match &value {
            ConstValue::RawPtr { target, offset, .. }
            | ConstValue::Ref { target, offset, .. }
            | ConstValue::Slice { target, offset, .. }
            | ConstValue::RawSlice { target, offset, .. } => (*target, *offset),
            ConstValue::Int { .. } => {
                return Err(self.shape_fault("pointer-to-integer cast", "an integer", span));
            }
            other => {
                return Err(self.shape_fault(
                    "pointer-to-integer cast",
                    crate::store::shape(other),
                    span,
                ));
            }
        };
        let address = self.expose_address(cell, offset);
        Ok(ConstValue::Int {
            bits: u128::from(width_mask(u128::from(address), self.pointer_width)),
            ty,
        })
    }
}

/// Truncates a value to a pointer's width.
fn width_mask(bits: u128, pointer_width: u8) -> u64 {
    let width = u32::from(pointer_width).min(128);
    let masked = if width >= 128 {
        bits
    } else {
        bits & ((1u128 << width) - 1)
    };
    masked as u64
}
