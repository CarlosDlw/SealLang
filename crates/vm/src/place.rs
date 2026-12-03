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

use seal_interp::{AllocId, ConstValue};
use seal_mir::{Place, PlaceRoot, Projection};
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use crate::error::{FaultKind, VmError};
use crate::heap::HeapPointer;
use crate::interp::Machine;
use crate::projection;
use crate::store::{Step, read_at, write_at};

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
}

impl Resolved {
    /// Returns the type stored at the place.
    pub(crate) fn ty(&self) -> TyId {
        match self {
            Self::Slot { ty, .. } | Self::Heap { ty, .. } => *ty,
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
        }
    }
}

/// The state of a resolution while projections are applied.
enum State {
    /// Inside a frame slot's typed tree.
    Slot {
        /// The slot the path starts at.
        alloc: AllocId,
        /// The path so far.
        path: Vec<Step>,
        /// The type at the end of the path.
        ty: TyId,
    },
    /// Inside a heap region's bytes.
    Heap {
        /// The cell that names the region.
        cell: AllocId,
        /// The pointer to the region's first byte.
        base: HeapPointer,
        /// The byte offset so far.
        offset: u64,
        /// The type at the offset.
        ty: TyId,
    },
}

impl Machine<'_> {
    /// Resolves a place to its storage and type.
    pub(crate) fn resolve_place(&mut self, place: &Place, span: Span) -> Result<Resolved, VmError> {
        let mut state = match place.root {
            PlaceRoot::Local(local) => {
                let (alloc, ty) = self.local_cell(local, span)?;
                match self.store.heap_of(alloc) {
                    Some(base) => State::Heap {
                        cell: alloc,
                        base,
                        offset: 0,
                        ty,
                    },
                    None => State::Slot {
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
            state = self.project(state, projection, span)?;
        }
        Ok(match state {
            State::Slot { alloc, path, ty } => Resolved::Slot { alloc, path, ty },
            State::Heap {
                cell,
                base,
                offset,
                ty,
            } => Resolved::Heap {
                cell,
                base,
                offset,
                ty,
            },
        })
    }

    /// Applies one projection to the current state.
    fn project(
        &mut self,
        state: State,
        projection: &Projection,
        span: Span,
    ) -> Result<State, VmError> {
        match (state, projection) {
            (
                State::Slot {
                    alloc,
                    mut path,
                    ty,
                },
                Projection::Field(field),
            ) => {
                let (index, next) = projection::struct_field(self.tcx, ty, *field)
                    .ok_or_else(|| self.projection_fault("field", span))?;
                path.push(Step::Field(index));
                Ok(State::Slot {
                    alloc,
                    path,
                    ty: next,
                })
            }
            (
                State::Heap {
                    cell,
                    base,
                    offset,
                    ty,
                },
                Projection::Field(field),
            ) => {
                let TyKind::Adt { adt, args } = self.kind(ty) else {
                    return Err(self.projection_fault("field", span));
                };
                let (index, next) = projection::struct_field(self.tcx, ty, *field)
                    .ok_or_else(|| self.projection_fault("field", span))?;
                let layouts = self
                    .layouts()
                    .field_layouts_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                let field_offset = layouts
                    .get(index)
                    .ok_or_else(|| self.projection_fault("field", span))?
                    .offset;
                Ok(State::Heap {
                    cell,
                    base,
                    offset: offset + field_offset,
                    ty: next,
                })
            }
            (
                State::Slot {
                    alloc,
                    mut path,
                    ty,
                },
                Projection::VariantField { variant, field },
            ) => {
                let (index, next) = projection::variant_field(self.tcx, ty, *variant, *field)
                    .ok_or_else(|| self.projection_fault("variant field", span))?;
                path.push(Step::VariantField(*variant, index));
                Ok(State::Slot {
                    alloc,
                    path,
                    ty: next,
                })
            }
            (
                State::Heap {
                    cell,
                    base,
                    offset,
                    ty,
                },
                Projection::VariantField { variant, field },
            ) => {
                let TyKind::Adt { adt, args } = self.kind(ty) else {
                    return Err(self.projection_fault("variant field", span));
                };
                let (index, next) = projection::variant_field(self.tcx, ty, *variant, *field)
                    .ok_or_else(|| self.projection_fault("variant field", span))?;
                let layout = self
                    .layouts()
                    .enum_layout_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                let variant_layout = layout
                    .variants
                    .get(variant.index() as usize)
                    .ok_or_else(|| self.projection_fault("variant field", span))?;
                let field_offset = variant_layout
                    .fields
                    .get(index)
                    .ok_or_else(|| self.projection_fault("variant field", span))?
                    .offset;
                Ok(State::Heap {
                    cell,
                    base,
                    offset: offset + field_offset,
                    ty: next,
                })
            }
            (
                State::Slot {
                    alloc,
                    mut path,
                    ty,
                },
                Projection::TupleField(index),
            ) => {
                let next = projection::tuple_element(self.tcx, ty, *index)
                    .ok_or_else(|| self.projection_fault("tuple field", span))?;
                path.push(Step::TupleField(*index as usize));
                Ok(State::Slot {
                    alloc,
                    path,
                    ty: next,
                })
            }
            (
                State::Heap {
                    cell,
                    base,
                    offset,
                    ty,
                },
                Projection::TupleField(index),
            ) => {
                let next = projection::tuple_element(self.tcx, ty, *index)
                    .ok_or_else(|| self.projection_fault("tuple field", span))?;
                let layouts = self
                    .layouts()
                    .tuple_field_layouts(ty)
                    .map_err(|error| self.layout_fault(error, span))?;
                let field_offset = layouts
                    .get(*index as usize)
                    .ok_or_else(|| self.projection_fault("tuple field", span))?
                    .offset;
                Ok(State::Heap {
                    cell,
                    base,
                    offset: offset + field_offset,
                    ty: next,
                })
            }
            (
                State::Slot {
                    alloc,
                    mut path,
                    ty,
                },
                Projection::Index { local, constant },
            ) => {
                let index = self.index_value(*local, *constant, span)?;
                let Some(element) = projection::element_ty(self.tcx, ty) else {
                    return Err(self.projection_fault("index", span));
                };
                path.push(Step::Index(index));
                Ok(State::Slot {
                    alloc,
                    path,
                    ty: element,
                })
            }
            (
                State::Heap {
                    cell,
                    base,
                    offset,
                    ty,
                },
                Projection::Index { local, constant },
            ) => {
                let index = self.index_value(*local, *constant, span)?;
                let Some(element) = projection::element_ty(self.tcx, ty) else {
                    return Err(self.projection_fault("index", span));
                };
                let stride = self.size_of_ty(element, span)?;
                let delta = index
                    .checked_mul(stride)
                    .ok_or_else(|| self.projection_fault("index", span))?;
                Ok(State::Heap {
                    cell,
                    base,
                    offset: offset + delta,
                    ty: element,
                })
            }
            (
                State::Slot {
                    alloc,
                    mut path,
                    ty,
                },
                Projection::UnionField(field),
            ) => {
                let next = projection::union_field(self.tcx, ty, *field)
                    .ok_or_else(|| self.projection_fault("union field", span))?;
                path.push(Step::UnionField(*field));
                Ok(State::Slot {
                    alloc,
                    path,
                    ty: next,
                })
            }
            (
                State::Heap {
                    cell,
                    base,
                    offset,
                    ty,
                },
                Projection::UnionField(field),
            ) => {
                let next = projection::union_field(self.tcx, ty, *field)
                    .ok_or_else(|| self.projection_fault("union field", span))?;
                Ok(State::Heap {
                    cell,
                    base,
                    offset,
                    ty: next,
                })
            }
            (state, Projection::Deref | Projection::RawDeref) => {
                let pointer = self.pointer_of(state, span)?;
                let (target, target_offset, pointee) = pointer;
                match self.store.heap_of(target) {
                    Some(base) => {
                        let cell = target;
                        Ok(State::Heap {
                            cell,
                            base,
                            offset: target_offset,
                            ty: pointee,
                        })
                    }
                    None => {
                        if target_offset != 0 {
                            return Err(self.unsupported(
                                "pointer into a frame slot with a nonzero byte offset",
                                span,
                            ));
                        }
                        Ok(State::Slot {
                            alloc: target,
                            path: Vec::new(),
                            ty: pointee,
                        })
                    }
                }
            }
        }
    }

    /// Reads the pointer a state currently holds and names.
    fn pointer_of(&self, state: State, span: Span) -> Result<(AllocId, u64, TyId), VmError> {
        let value = match &state {
            State::Slot { alloc, path, ty } => {
                let resolved = Resolved::Slot {
                    alloc: *alloc,
                    path: path.clone(),
                    ty: *ty,
                };
                self.read_resolved(&resolved, span)?
            }
            State::Heap {
                cell,
                base,
                offset,
                ty,
            } => {
                let resolved = Resolved::Heap {
                    cell: *cell,
                    base: *base,
                    offset: *offset,
                    ty: *ty,
                };
                self.read_resolved(&resolved, span)?
            }
        };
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
            } => Ok((target, offset, pointee)),
            ConstValue::RawSlice { .. } | ConstValue::Slice { .. } => {
                Err(self.unsupported("dereference of a fat pointer (slices are not loaded)", span))
            }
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
                    .map_err(|kind| self.fault(kind, span))
            }
            Resolved::Heap {
                base, offset, ty, ..
            } => {
                let ty = *ty;
                self.store_bytes(*base, *offset, ty, &value, span)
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
            _ => {
                // A projection leaves its tree shape intact, and heap bytes have
                // no uninitialized marker: both read the value and report a move.
                self.read_resolved(resolved, span)
            }
        }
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
