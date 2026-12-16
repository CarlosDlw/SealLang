//! Place resolution: a place is either a path into a typed tree or a byte range.
//!
//! A frame local lives in a slot, and a place inside it is a path into its value:
//! the VM needs no layout to read `p.y`, and an invalid access is a fault rather
//! than memory corruption. A heap region lives in bytes, and a place inside it is
//! a byte offset and a type: `seal-layout` decides the offsets, so they are the
//! ones code generation uses.
//!
//! A dereference moves between the two. `*p` where `p` names a slot stays a path
//! (the borrow checker proved the local is live); `*p` where `p` names a heap
//! region becomes a byte offset, which is what makes `ptr.add(i)` expressible.
//!
//! The child constructors ([`Machine::field_place`] and its siblings) are the one
//! place that knows how a projection moves through the two modes, so resolution
//! and drop glue take the same path and cannot disagree about an offset.

use seal_def::DefId;
use seal_interp::{AllocId, ConstValue};
use seal_mir::{Place, PlaceRoot, Projection};
use seal_span::Span;
use seal_ty::{TyId, TyKind, VariantIdx};

use crate::error::{FaultKind, VmError};
use crate::heap::HeapPointer;
use crate::interp::Machine;
use crate::projection;
use crate::store::{Step, read_at, write_at};

/// Returns the byte range a fat pointer names, when it names one.
fn slice_parts(value: &ConstValue) -> Option<(AllocId, u64, u64, TyId)> {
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
        } => Some((*target, *offset, *length, *element)),
        _ => None,
    }
}

/// A resolved place.
#[derive(Clone, Debug)]
pub(crate) enum Resolved {
    /// A place inside a frame slot: a path into a typed tree.
    Slot {
        /// The slot the place is rooted in.
        alloc: AllocId,
        /// The path from the slot's value to the place.
        path: Vec<Step>,
        /// The type stored at the place.
        ty: TyId,
    },
    /// A place inside a heap region: a byte offset and the type there.
    Heap {
        /// The cell that names the region.
        cell: AllocId,
        /// The pointer to the region's first byte.
        base: HeapPointer,
        /// The byte offset of the place inside the region.
        offset: u64,
        /// The type stored at the place.
        ty: TyId,
    },
    /// A slice: a byte range with a known length, reached through a fat pointer.
    ///
    /// A slice has no size, so it is never loaded as a value. It exists so that
    /// `bytes[i]` reaches the element and so that the index is checked against the
    /// length the fat pointer carries.
    Slice {
        /// The cell that names the region the elements live in.
        target: AllocId,
        /// The byte offset of the first element.
        offset: u64,
        /// The number of elements.
        length: u64,
        /// The slice's own type, `[T]`, which states the element type.
        ty: TyId,
    },
}

impl Resolved {
    /// Returns the type stored at the place.
    pub(crate) fn ty(&self) -> TyId {
        match self {
            Self::Slot { ty, .. } | Self::Heap { ty, .. } | Self::Slice { ty, .. } => *ty,
        }
    }

    /// Returns the address a reference to this place would carry.
    ///
    /// A slot only has an address at its root, because a projection inside a
    /// typed tree has no byte position; a heap place always has one.
    pub(crate) fn address(&self) -> Option<(AllocId, u64)> {
        match self {
            Self::Slot { alloc, path, .. } if path.is_empty() => Some((*alloc, 0)),
            Self::Slot { .. } => None,
            Self::Heap { cell, offset, .. } => Some((*cell, *offset)),
            // A slice has no address of its own: only its elements do, and each
            // one is reached by indexing it.
            Self::Slice { .. } => None,
        }
    }

    /// Returns the same place rooted at another slot.
    ///
    /// Drop glue uses it to give a value without an address one to borrow: the
    /// destructor then runs against the copy, which is what its mutations mean
    /// once the value is leaving.
    pub(crate) fn rebased(&self, alloc: AllocId) -> Self {
        Self::Slot {
            alloc,
            path: Vec::new(),
            ty: self.ty(),
        }
    }
}

impl Machine<'_> {
    /// Resolves a place to its storage and type.
    pub(crate) fn resolve_place(&mut self, place: &Place, span: Span) -> Result<Resolved, VmError> {
        // A union holds one member at a time, so a member the tree does not hold
        // is those bytes read as another type. Only a region can answer that, and
        // promotion keeps the cell's identity, so the resolution itself is the one
        // any other place would take.
        if place
            .projections
            .iter()
            .any(|projection| matches!(projection, Projection::UnionField(_)))
        {
            if let PlaceRoot::Local(local) = place.root {
                let (alloc, _) = self.local_cell(local, span)?;
                self.promote_slot(alloc, span)?;
            }
        }
        let mut state = match place.root {
            PlaceRoot::Local(local) => {
                let (alloc, ty) = self.local_cell(local, span)?;
                match self.store.heap_of(alloc) {
                    Some(base) => Resolved::Heap {
                        cell: alloc,
                        base,
                        offset: 0,
                        ty,
                    },
                    None => Resolved::Slot {
                        alloc,
                        path: Vec::new(),
                        ty,
                    },
                }
            }
            PlaceRoot::Static(def) | PlaceRoot::Const(def) => {
                return Err(self.unsupported(
                    format!("place rooted in `{def:?}` (constants and statics are not loaded)"),
                    span,
                ));
            }
        };
        for projection in &place.projections {
            state = self.project(&state, projection, span)?;
        }
        Ok(state)
    }

    /// Applies one projection to a resolved place.
    fn project(
        &self,
        state: &Resolved,
        projection: &Projection,
        span: Span,
    ) -> Result<Resolved, VmError> {
        let ty = state.ty();
        match projection {
            Projection::Field(field) => {
                let (index, next) = projection::struct_field(self.env.types(), ty, *field)
                    .ok_or_else(|| self.projection_fault("field", span))?;
                self.field_place(state, ty, index, next, span)
            }
            Projection::VariantField { variant, field } => {
                let (index, next) =
                    projection::variant_field(self.env.types(), ty, *variant, *field)
                        .ok_or_else(|| self.projection_fault("variant field", span))?;
                self.variant_field_place(state, ty, *variant, index, next, span)
            }
            Projection::TupleField(index) => {
                let next = projection::tuple_element(self.env.types(), ty, *index)
                    .ok_or_else(|| self.projection_fault("tuple field", span))?;
                self.tuple_field_place(state, ty, *index as usize, next, span)
            }
            Projection::Index { local, constant } => {
                let index = self.index_value(*local, *constant, span)?;
                let Some(element) = projection::element_ty(self.env.types(), ty) else {
                    return Err(self.projection_fault("index", span));
                };
                // The element count is stated by the value itself: an array's
                // declared length, or the metadata a slice carries.
                let length = match state {
                    Resolved::Slice { length, .. } => Some(*length),
                    _ => match self.kind(ty) {
                        TyKind::Array { length, .. } => {
                            Some(self.env.types().const_to_u64(length).ok_or_else(|| {
                                self.unsupported("array length is not concrete", span)
                            })?)
                        }
                        _ => None,
                    },
                };
                if let Some(length) = length {
                    if index >= length {
                        return Err(self.fault(FaultKind::IndexOutOfBounds { index, length }, span));
                    }
                }
                self.element_place(state, index, element, span)
            }
            Projection::UnionField(field) => {
                let next = projection::union_field(self.env.types(), ty, *field)
                    .ok_or_else(|| self.projection_fault("union field", span))?;
                self.union_field_place(state, *field, next, span)
            }
            Projection::Deref | Projection::RawDeref => {
                // A fat pointer dereferences to a slice, which is indexable and
                // never loaded: its length is what the index is checked against.
                let value = self.read_resolved(state, span)?;
                if let Some((target, offset, length, element)) = slice_parts(&value) {
                    return Ok(Resolved::Slice {
                        target,
                        offset,
                        length,
                        ty: self.env.types().slice_ty(element),
                    });
                }
                let (target, offset, pointee) = self.pointer_parts(&value, span)?;
                // A pointer the program built from an integer names an address
                // with no storage, so there is nothing a dereference could read.
                if let Some(address) = self.store.address_of(target) {
                    return Err(self.fault(
                        FaultKind::AddressOnlyPointer {
                            address: address.wrapping_add(offset),
                        },
                        span,
                    ));
                }
                match self.store.heap_of(target) {
                    Some(base) => Ok(Resolved::Heap {
                        cell: target,
                        base,
                        offset,
                        ty: pointee,
                    }),
                    None => {
                        if offset != 0 {
                            return Err(self.unsupported(
                                "pointer into a frame slot with a nonzero byte offset",
                                span,
                            ));
                        }
                        Ok(Resolved::Slot {
                            alloc: target,
                            path: Vec::new(),
                            ty: pointee,
                        })
                    }
                }
            }
        }
    }

    /// Returns the place a struct field occupies inside `place`.
    ///
    /// `ty` is the aggregate's type and `index` the field's declaration index;
    /// the caller has already resolved both from the projection.
    pub(crate) fn field_place(
        &self,
        place: &Resolved,
        ty: TyId,
        index: usize,
        field_ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        match place {
            Resolved::Slot { alloc, path, .. } => {
                let mut path = path.clone();
                path.push(Step::Field(index));
                Ok(Resolved::Slot {
                    alloc: *alloc,
                    path,
                    ty: field_ty,
                })
            }
            Resolved::Heap {
                cell, base, offset, ..
            } => {
                let TyKind::Adt { adt, args, .. } = self.kind(ty) else {
                    return Err(self.projection_fault("field", span));
                };
                let layouts = self
                    .layouts()
                    .field_layouts_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                let delta = layouts
                    .get(index)
                    .ok_or_else(|| self.projection_fault("field", span))?
                    .offset;
                Ok(Resolved::Heap {
                    cell: *cell,
                    base: *base,
                    offset: offset + delta,
                    ty: field_ty,
                })
            }
            Resolved::Slice { .. } => Err(self.projection_fault("field", span)),
        }
    }

    /// Returns the place a variant field occupies inside `place`.
    pub(crate) fn variant_field_place(
        &self,
        place: &Resolved,
        ty: TyId,
        variant: VariantIdx,
        index: usize,
        field_ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        match place {
            Resolved::Slot { alloc, path, .. } => {
                let mut path = path.clone();
                path.push(Step::VariantField(variant, index));
                Ok(Resolved::Slot {
                    alloc: *alloc,
                    path,
                    ty: field_ty,
                })
            }
            Resolved::Heap {
                cell, base, offset, ..
            } => {
                let TyKind::Adt { adt, args, .. } = self.kind(ty) else {
                    return Err(self.projection_fault("variant field", span));
                };
                let layout = self
                    .layouts()
                    .enum_layout_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                let delta = layout
                    .variants
                    .get(variant.index() as usize)
                    .and_then(|active| active.fields.get(index))
                    .ok_or_else(|| self.projection_fault("variant field", span))?
                    .offset;
                Ok(Resolved::Heap {
                    cell: *cell,
                    base: *base,
                    offset: offset + delta,
                    ty: field_ty,
                })
            }
            Resolved::Slice { .. } => Err(self.projection_fault("variant field", span)),
        }
    }

    /// Returns the place a tuple element occupies inside `place`.
    pub(crate) fn tuple_field_place(
        &self,
        place: &Resolved,
        ty: TyId,
        index: usize,
        element_ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        match place {
            Resolved::Slot { alloc, path, .. } => {
                let mut path = path.clone();
                path.push(Step::TupleField(index));
                Ok(Resolved::Slot {
                    alloc: *alloc,
                    path,
                    ty: element_ty,
                })
            }
            Resolved::Heap {
                cell, base, offset, ..
            } => {
                let layouts = self
                    .layouts()
                    .tuple_field_layouts(ty)
                    .map_err(|error| self.layout_fault(error, span))?;
                let delta = layouts
                    .get(index)
                    .ok_or_else(|| self.projection_fault("tuple field", span))?
                    .offset;
                Ok(Resolved::Heap {
                    cell: *cell,
                    base: *base,
                    offset: offset + delta,
                    ty: element_ty,
                })
            }
            Resolved::Slice { .. } => Err(self.projection_fault("tuple field", span)),
        }
    }

    /// Returns the place an array element occupies inside `place`.
    pub(crate) fn element_place(
        &self,
        place: &Resolved,
        index: u64,
        element_ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        match place {
            Resolved::Slot { alloc, path, .. } => {
                let mut path = path.clone();
                path.push(Step::Index(index));
                Ok(Resolved::Slot {
                    alloc: *alloc,
                    path,
                    ty: element_ty,
                })
            }
            Resolved::Heap {
                cell, base, offset, ..
            } => {
                let stride = self.size_of_ty(element_ty, span)?;
                let delta = index
                    .checked_mul(stride)
                    .ok_or_else(|| self.projection_fault("index", span))?;
                Ok(Resolved::Heap {
                    cell: *cell,
                    base: *base,
                    offset: offset + delta,
                    ty: element_ty,
                })
            }
            Resolved::Slice { target, offset, .. } => {
                self.slice_element(*target, *offset, index, element_ty, span)
            }
        }
    }

    /// Returns the place a union's active member occupies inside `place`.
    ///
    /// Every member starts at the union's first byte, so only the type changes.
    pub(crate) fn union_field_place(
        &self,
        place: &Resolved,
        field: DefId,
        field_ty: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        Ok(match place {
            Resolved::Slot { alloc, path, .. } => {
                let mut path = path.clone();
                path.push(Step::UnionField(field));
                Resolved::Slot {
                    alloc: *alloc,
                    path,
                    ty: field_ty,
                }
            }
            Resolved::Heap {
                cell, base, offset, ..
            } => Resolved::Heap {
                cell: *cell,
                base: *base,
                offset: *offset,
                ty: field_ty,
            },
            Resolved::Slice { .. } => return Err(self.projection_fault("union field", span)),
        })
    }

    /// Returns what a pointer value names: its cell, byte offset, and pointee.
    pub(crate) fn pointer_parts(
        &self,
        value: &ConstValue,
        span: Span,
    ) -> Result<(AllocId, u64, TyId), VmError> {
        match value {
            ConstValue::Ref {
                target,
                offset,
                pointee,
                ..
            }
            | ConstValue::RawPtr {
                target,
                offset,
                pointee,
                ..
            } => Ok((*target, *offset, *pointee)),
            // A trait-object pointer names its data and the concrete type that data
            // has, so dereferencing it yields the value the object erases.
            ConstValue::Dyn {
                data,
                data_offset,
                concrete,
                ..
            }
            | ConstValue::RawDyn {
                data,
                data_offset,
                concrete,
                ..
            } => Ok((*data, *data_offset, *concrete)),
            ConstValue::RawSlice { .. } | ConstValue::Slice { .. } => Err(self.unsupported(
                "a thin pointer to a slice (a fat pointer is indexed, not cast)",
                span,
            )),
            _ => Err(self.fault(FaultKind::NotAPointer, span)),
        }
    }

    /// Reads the value a resolved place names.
    pub(crate) fn read_resolved(
        &self,
        resolved: &Resolved,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        match resolved {
            Resolved::Slot { alloc, path, .. } => {
                // A path a move took out is as dead as a whole slot that was moved
                // out: reading it is a fault, never a stale value.
                if !path.is_empty() && self.store.is_moved(*alloc, path) {
                    return Err(self.fault(FaultKind::UninitializedPlace, span));
                }
                let root = self
                    .store
                    .read(*alloc)
                    .map_err(|kind| self.fault(kind, span))?;
                read_at(root, path)
                    .cloned()
                    .map_err(|kind| self.fault(kind, span))
            }
            Resolved::Heap {
                base, offset, ty, ..
            } => self.load_bytes(*base, *offset, *ty, span),
            Resolved::Slice { .. } => {
                Err(self.unsupported("loading a slice as one value (it has no size)", span))
            }
        }
    }

    /// Writes a value to a resolved place.
    pub(crate) fn write_resolved(
        &mut self,
        resolved: &Resolved,
        value: ConstValue,
        span: Span,
    ) -> Result<(), VmError> {
        match resolved {
            Resolved::Slot { alloc, path, .. } => {
                if path.is_empty() {
                    self.store
                        .write(*alloc, value)
                        .map_err(|kind| self.fault(kind, span))?;
                    return Ok(());
                }
                let mut root = self
                    .store
                    .read(*alloc)
                    .map_err(|kind| self.fault(kind, span))?
                    .clone();
                write_at(&mut root, path, value).map_err(|kind| self.fault(kind, span))?;
                self.store
                    .write(*alloc, root)
                    .map_err(|kind| self.fault(kind, span))?;
                // The write revived the path and everything under it.
                self.store.clear_moved(*alloc, path);
                Ok(())
            }
            Resolved::Heap {
                cell,
                base,
                offset,
                ty,
            } => {
                let ty = *ty;
                let (cell, offset) = (*cell, *offset);
                self.store_bytes(*base, offset, ty, &value, span)?;
                // The write initialized the offset again, so a drop here owns a
                // value once more.
                self.store.clear_moved_offset(cell, offset);
                Ok(())
            }
            Resolved::Slice { .. } => {
                Err(self.unsupported("storing a slice as one value (it has no size)", span))
            }
        }
    }

    /// Moves the value out of a resolved place.
    pub(crate) fn take_resolved(
        &mut self,
        resolved: &Resolved,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        match resolved {
            Resolved::Slot { alloc, path, .. } if path.is_empty() => self
                .store
                .take(*alloc)
                .map_err(|kind| self.fault(kind, span)),
            Resolved::Slot { alloc, path, .. } => {
                // A projection leaves its tree shape intact, so the move is what
                // the slot's drop flags record: glue reads them to know which
                // paths already left.
                let value = self.read_resolved(resolved, span)?;
                self.store.mark_moved(*alloc, path);
                Ok(value)
            }
            Resolved::Heap { cell, offset, .. } => {
                // Heap bytes have no uninitialized marker of their own, so the
                // move records the offset: the bytes stay, and the drop that
                // descends on them later must leave the value alone.
                let value = self.read_resolved(resolved, span)?;
                self.store.mark_moved_offset(*cell, *offset);
                Ok(value)
            }
            Resolved::Slice { .. } => {
                Err(self.unsupported("moving a slice out as one value (it has no size)", span))
            }
        }
    }

    /// Returns the place one element of a slice occupies.
    ///
    /// A slice over a heap region is a byte range, and a slice over a frame slot
    /// names the array the slot holds, so the element is an index into it.
    pub(crate) fn slice_element(
        &self,
        target: AllocId,
        offset: u64,
        index: u64,
        element: TyId,
        span: Span,
    ) -> Result<Resolved, VmError> {
        let stride = self.size_of_ty(element, span)?;
        let delta = index
            .checked_mul(stride)
            .ok_or_else(|| self.projection_fault("index", span))?;
        let at = offset
            .checked_add(delta)
            .ok_or_else(|| self.projection_fault("index", span))?;
        match self.store.heap_of(target) {
            Some(base) => Ok(Resolved::Heap {
                cell: target,
                base,
                offset: at,
                ty: element,
            }),
            None => {
                if stride == 0 {
                    return Ok(Resolved::Slot {
                        alloc: target,
                        path: vec![Step::Index(index)],
                        ty: element,
                    });
                }
                if at % stride != 0 {
                    return Err(self.unsupported(
                        "slice element at a byte offset that is not an element boundary",
                        span,
                    ));
                }
                Ok(Resolved::Slot {
                    alloc: target,
                    path: vec![Step::Index(at / stride)],
                    ty: element,
                })
            }
        }
    }

    /// Returns the address of a place, giving a slot one when it has none.
    ///
    /// A slot is a typed tree, so a place inside it has no byte position. Taking
    /// a reference to such a place is what makes one necessary, and the honest
    /// answer is to move the slot's value into a heap region and keep the cell
    /// identifier: everything that already named the local keeps working, and the
    /// place now has the byte address the layout gives it.
    pub(crate) fn address_of_place(
        &mut self,
        resolved: &Resolved,
        span: Span,
    ) -> Result<(AllocId, u64), VmError> {
        if let Some(address) = resolved.address() {
            return Ok(address);
        }
        let Resolved::Slot { alloc, path, .. } = resolved else {
            return Err(self.fault(FaultKind::InvalidPlace, span));
        };
        self.promote_slot(*alloc, span)?;
        let slot_ty = self
            .store
            .ty(*alloc)
            .ok_or_else(|| self.fault(FaultKind::InvalidPlace, span))?;
        let offset = projection::offset_of_path(self.env.types(), &self.layouts(), slot_ty, path)
            .ok_or_else(|| self.projection_fault("field", span))?;
        Ok((*alloc, offset))
    }

    /// Moves a slot's value into a heap region, keeping the cell's identity.
    ///
    /// A place inside a slot is a typed tree and has no byte position, so a
    /// pointer that names one can only be honored once the value lives in bytes.
    /// The cell keeps its identifier, so everything that already named the local
    /// keeps working, and the region is released when the frame ends.
    pub(crate) fn promote_slot(&mut self, alloc: AllocId, span: Span) -> Result<(), VmError> {
        if self.store.heap_of(alloc).is_some() {
            return Ok(());
        }
        // A cell that names only an address has no value to move, and a cell that
        // names none has nothing to promote.
        let slot_ty = self
            .store
            .ty(alloc)
            .ok_or_else(|| self.fault(FaultKind::InvalidPlace, span))?;
        let layout = self
            .layouts()
            .layout_of(slot_ty)
            .map_err(|error| self.layout_fault(error, span))?;
        let pointer = match self
            .store
            .heap_mut()
            .allocate(layout.size(), layout.align())
        {
            Ok(pointer) => pointer,
            Err(fault) => return Err(self.heap_fault(fault, span)),
        };
        let value = self
            .store
            .read(alloc)
            .map_err(|kind| self.fault(kind, span))?
            .clone();
        self.store_bytes(pointer, 0, slot_ty, &value, span)?;
        self.store
            .promote(alloc, pointer)
            .map_err(|kind| self.fault(kind, span))?;
        Ok(())
    }

    /// Returns the slot and type of one local of the current frame.
    fn local_cell(&self, local: seal_mir::LocalId, span: Span) -> Result<(AllocId, TyId), VmError> {
        let frame = self.frames.last().ok_or_else(|| {
            self.fault(
                FaultKind::MissingLocal {
                    local: local.index(),
                },
                span,
            )
        })?;
        let alloc = *frame.locals.get(local.index() as usize).ok_or_else(|| {
            self.fault(
                FaultKind::MissingLocal {
                    local: local.index(),
                },
                span,
            )
        })?;
        let ty = self.store.ty(alloc).ok_or_else(|| {
            self.fault(
                FaultKind::MissingLocal {
                    local: local.index(),
                },
                span,
            )
        })?;
        Ok((alloc, ty))
    }

    /// Returns whether a resolved place currently holds a value.
    ///
    /// A whole slot records that it was moved out; a projection inside a tree and
    /// a heap region have no such marker, so they answer from what is there.
    pub(crate) fn is_initialized(&self, place: &Resolved) -> bool {
        match place {
            Resolved::Slot { alloc, path, .. } => {
                if self.store.is_moved(*alloc, path) {
                    return false;
                }
                let Ok(root) = self.store.read(*alloc) else {
                    return false;
                };
                read_at(root, path).is_ok()
            }
            Resolved::Heap { cell, offset, .. } => !self.store.is_moved_offset(*cell, *offset),
            Resolved::Slice { .. } => true,
        }
    }

    /// Reads the value of an index projection.
    fn index_value(
        &self,
        local: seal_mir::LocalId,
        constant: Option<u64>,
        span: Span,
    ) -> Result<u64, VmError> {
        if let Some(index) = constant {
            return Ok(index);
        }
        let (alloc, _) = self.local_cell(local, span)?;
        let value = self
            .store
            .read(alloc)
            .map_err(|kind| self.fault(kind, span))?;
        Ok(value.bits())
    }
}
