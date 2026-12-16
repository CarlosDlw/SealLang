//! Drop glue.
//!
//! The MIR records where a value leaves scope (`Drop`), where a pointer's
//! pointee is destroyed (`DropInPlace`), and where a partially consumed array
//! gives up its remaining elements (`DropRemaining`). What runs is glue, in the
//! order the language defines: the destructor first, then the fields in
//! declaration order, an enum's active variant only, and an array from its first
//! live element to its last.
//!
//! The destructor is a declared method, so it runs on the ordinary call path: the
//! glue builds the receiver pointer the declaration asks for and calls it, which
//! means a destructor is traced, budgeted, and reported like any other call.
//! Everything after it is glue: a field of a type that has no destructor costs
//! nothing, and a type with no destructor and no such field never reaches here.

use seal_def::DefId;
use seal_interp::ConstValue;
use seal_mir::LocalId;
use seal_span::Span;
use seal_ty::{AdtId, Instance, SubstsId, TyKind};

use crate::error::{FaultKind, VmError};
use crate::interp::Machine;
use crate::place::Resolved;
use crate::projection;
use crate::store::shape;

/// The local that holds a function's first parameter.
///
/// Local zero is the return place, so the receiver of a destructor is local one.
fn receiver_local() -> LocalId {
    LocalId::from_u32(1).expect("the first parameter is local one")
}

impl Machine<'_> {
    /// Runs the drop glue the value in `place` needs, and consumes it.
    ///
    /// A value without a destructor anywhere inside it leaves nothing to do, so
    /// the statement is a move and not a traversal.
    pub(crate) fn drop_place(&mut self, place: &Resolved, span: Span) -> Result<(), VmError> {
        // A place the program already moved out needs no destructor, and running
        // one would release what its new owner now owns. A slot records the path
        // a move took; a region records the byte offset, because its bytes carry
        // no uninitialized marker of their own.
        match place {
            Resolved::Slot { alloc, path, .. } => {
                if !path.is_empty() && self.store.is_moved(*alloc, path) {
                    return Ok(());
                }
            }
            Resolved::Heap { cell, offset, .. } => {
                if self.store.is_moved_offset(*cell, *offset) {
                    return Ok(());
                }
            }
            Resolved::Slice { .. } => {}
        }
        let ty = place.ty();
        if !self.env.types().needs_drop(ty) {
            return self.take_resolved(place, span).map(|_| ());
        }
        // A destructor receives a pointer to the value. A place with an address
        // lends its own storage; a projection inside a frame slot has none, so the
        // value is staged in a slot and the destructor's mutations die with it,
        // which is what they mean for a value that is leaving.
        let storage = match place.address() {
            Some(_) => place.clone(),
            None => {
                let value = self.take_resolved(place, span)?;
                let alloc = self.store.push(ty, Some(value));
                place.rebased(alloc)
            }
        };
        self.drop_storage(&storage, span)?;
        if let Resolved::Slot { alloc, path, .. } = place {
            // A destructor may have taken a reference into the value and so
            // promoted its slot to a heap region. The value left with the
            // destructor either way; the region ends with the frame.
            if path.is_empty() && self.store.heap_of(*alloc).is_none() {
                self.store
                    .take(*alloc)
                    .map_err(|kind| self.fault(kind, span))?;
            }
        }
        Ok(())
    }

    /// Drops every element of a slice.
    ///
    /// A slice's destructor drops its tail: the elements are separate values, so
    /// each one runs its own destructor where it lies.
    pub(crate) fn drop_slice(
        &mut self,
        target: seal_interp::AllocId,
        offset: u64,
        length: u64,
        element: seal_ty::TyId,
        span: Span,
    ) -> Result<(), VmError> {
        if !self.env.types().needs_drop(element) {
            return Ok(());
        }
        for index in 0..length {
            let place = self.slice_element(target, offset, index, element, span)?;
            self.drop_place(&place, span)?;
        }
        Ok(())
    }

    /// Runs the drop glue of the value stored in `place`, leaving it in place.
    fn drop_storage(&mut self, place: &Resolved, span: Span) -> Result<(), VmError> {
        let ty = place.ty();
        if !self.env.types().needs_drop(ty) {
            return Ok(());
        }
        match self.kind(ty) {
            TyKind::Adt { adt, args, .. } => self.drop_adt(place, adt, args, span),
            TyKind::Array { element, length } => {
                let Some(length) = self.env.types().const_to_u64(length) else {
                    return Err(self.unsupported("array length is not concrete", span));
                };
                for index in 0..length {
                    let child = self.element_place(place, index, element, span)?;
                    self.drop_place(&child, span)?;
                }
                Ok(())
            }
            TyKind::Tuple(tuple) => {
                for index in 0..self.env.types().tuple_len(tuple) {
                    let Some(element) = self.env.types().tuple_element(tuple, index) else {
                        return Err(self.projection_fault("tuple field", span));
                    };
                    let child = self.tuple_field_place(place, ty, index, element, span)?;
                    self.drop_place(&child, span)?;
                }
                Ok(())
            }
            // A type parameter is replaced by its argument before the VM sees the
            // body; if one survived, it has no destructor to run.
            TyKind::Param(_) => Ok(()),
            TyKind::Dyn { .. } => Err(self.unsupported(
                "drop of a trait object (destructor dispatch runs starting S5e)",
                span,
            )),
            _ => Ok(()),
        }
    }

    /// Runs one aggregate's destructor and then its fields.
    fn drop_adt(
        &mut self,
        place: &Resolved,
        adt: AdtId,
        args: SubstsId,
        span: Span,
    ) -> Result<(), VmError> {
        if let Some(method) = self.env.types().drop_method(adt) {
            self.run_destructor(method, args, place, span)?;
        }
        let declaration = self.env.types().adt(adt);
        // A union has no active member to drop: the language leaves that to
        // whoever knows which member was written.
        if declaration.is_union() {
            return Ok(());
        }
        // Fields are dropped one at a time, after the destructor, and each one is
        // read only if its type has a destructor. Reading the aggregate whole here
        // would decode the pointers it holds, including the one the destructor just
        // released, which is not a use of them.
        if declaration.is_struct() {
            for field in &declaration.fields {
                self.drop_field(place, field.def, None, span)?;
            }
            return Ok(());
        }
        let variant = self.active_variant(place, adt, args, span)?;
        let Some(active) = declaration.variants.get(variant.index() as usize) else {
            return Err(self.fault(
                FaultKind::InvalidVariant {
                    found: variant.index() as u64,
                },
                span,
            ));
        };
        for field in &active.fields {
            self.drop_field(place, field.def, Some(variant), span)?;
        }
        Ok(())
    }

    /// Drops one field of an aggregate, when its type has a destructor.
    fn drop_field(
        &mut self,
        place: &Resolved,
        field: DefId,
        variant: Option<seal_ty::VariantIdx>,
        span: Span,
    ) -> Result<(), VmError> {
        let ty = place.ty();
        let (index, field_ty) = match variant {
            Some(variant) => projection::variant_field(self.env.types(), ty, variant, field),
            None => projection::struct_field(self.env.types(), ty, field),
        }
        .ok_or_else(|| self.projection_fault("field", span))?;
        if !self.env.types().needs_drop(field_ty) {
            return Ok(());
        }
        let child = match variant {
            Some(variant) => self.variant_field_place(place, ty, variant, index, field_ty, span)?,
            None => self.field_place(place, ty, index, field_ty, span)?,
        };
        self.drop_place(&child, span)
    }

    /// Returns the variant an enum value currently names.
    ///
    /// The destructor may have written the discriminant, so this runs after it.
    fn active_variant(
        &self,
        place: &Resolved,
        adt: AdtId,
        args: SubstsId,
        span: Span,
    ) -> Result<seal_ty::VariantIdx, VmError> {
        match place {
            Resolved::Slot { .. } => match self.read_resolved(place, span)? {
                ConstValue::Variant { variant, .. } => Ok(variant),
                other => Err(self.fault(
                    FaultKind::ValueShape {
                        operation: "drop of an enum",
                        found: shape(&other),
                    },
                    span,
                )),
            },
            Resolved::Heap { base, offset, .. } => self.load_tag(*base, *offset, adt, args, span),
            Resolved::Slice { .. } => Err(self.unsupported(
                "destructor of a slice (its elements are dropped instead)",
                span,
            )),
        }
    }

    /// Calls one aggregate's destructor with a pointer to `place`.
    fn run_destructor(
        &mut self,
        method: DefId,
        args: SubstsId,
        place: &Resolved,
        span: Span,
    ) -> Result<(), VmError> {
        let instance = Instance::new(method, args);
        let body = self.body_for(instance, span)?;
        let receiver_ty = body
            .locals
            .get(receiver_local())
            .map(|declaration| declaration.ty)
            .ok_or_else(|| self.fault(FaultKind::MissingLocal { local: 1 }, span))?;
        let (target, offset) = place
            .address()
            .ok_or_else(|| self.unsupported("destructor of a place without an address", span))?;
        let receiver = match self.kind(receiver_ty) {
            TyKind::RawPtr { pointee, .. } => ConstValue::RawPtr {
                target,
                offset,
                pointee,
                mutable: true,
            },
            TyKind::Ref { kind, pointee, .. } => ConstValue::Ref {
                target,
                offset,
                pointee,
                kind,
            },
            _ => {
                return Err(self.fault(
                    FaultKind::ValueShape {
                        operation: "destructor receiver",
                        found: "a value that is not a pointer",
                    },
                    span,
                ));
            }
        };
        self.call(instance, &[receiver], span).map(|_| ())
    }
}
