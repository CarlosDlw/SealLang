//! Place resolution: a local plus projections, read and written structurally.
//!
//! A place names storage, so resolving one produces the slot that backs the
//! local, the path into its value, and the type at the end. No byte offsets are
//! involved: the value is a typed tree, and a path is a list of positions in it.
//! That is what makes an invalid access a fault instead of memory corruption.

use seal_interp::{AllocId, ConstValue};
use seal_mir::{Place, PlaceRoot, Projection};
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use crate::error::{FaultKind, VmError};
use crate::interp::Machine;
use crate::store::{Step, read_at, write_at};

/// A resolved place: a slot, a path into its value, and the type there.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    /// The slot the place is rooted in.
    pub(crate) alloc: AllocId,
    /// The path from the slot's value to the place.
    pub(crate) path: Vec<Step>,
    /// The type stored at the place.
    pub(crate) ty: TyId,
}

impl Machine<'_> {
    /// Resolves a place to its slot, path, and type.
    pub(crate) fn resolve_place(&mut self, place: &Place, span: Span) -> Result<Resolved, VmError> {
        let (mut alloc, mut ty) = match place.root {
            PlaceRoot::Local(local) => {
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
                (alloc, ty)
            }
            PlaceRoot::Static(def) | PlaceRoot::Const(def) => {
                return Err(self.unsupported(
                    format!("place rooted in `{def:?}` (constants and statics are not loaded)"),
                    span,
                ));
            }
        };
        let mut path = Vec::with_capacity(place.projections.len());
        for projection in &place.projections {
            match projection {
                Projection::Field(field) => {
                    let TyKind::Adt { adt, args } = self.kind(ty) else {
                        return Err(self.fault(
                            FaultKind::Projection {
                                projection: "field",
                            },
                            span,
                        ));
                    };
                    let declaration = self.tcx.adt(adt);
                    let index = declaration
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            self.fault(
                                FaultKind::Projection {
                                    projection: "field",
                                },
                                span,
                            )
                        })?;
                    ty = self.tcx.field_ty(adt, args, *field).ok_or_else(|| {
                        self.fault(
                            FaultKind::Projection {
                                projection: "field",
                            },
                            span,
                        )
                    })?;
                    path.push(Step::Field(index));
                }
                Projection::VariantField { variant, field } => {
                    let TyKind::Adt { adt, args } = self.kind(ty) else {
                        return Err(self.fault(
                            FaultKind::Projection {
                                projection: "variant field",
                            },
                            span,
                        ));
                    };
                    let declaration = self.tcx.adt(adt);
                    let variant_def = declaration
                        .variants
                        .get(variant.index() as usize)
                        .ok_or_else(|| {
                            self.fault(
                                FaultKind::Projection {
                                    projection: "variant field",
                                },
                                span,
                            )
                        })?;
                    let index = variant_def
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            self.fault(
                                FaultKind::Projection {
                                    projection: "variant field",
                                },
                                span,
                            )
                        })?;
                    ty = self
                        .tcx
                        .variant_field_ty(adt, args, *variant, *field)
                        .ok_or_else(|| {
                            self.fault(
                                FaultKind::Projection {
                                    projection: "variant field",
                                },
                                span,
                            )
                        })?;
                    path.push(Step::VariantField(*variant, index));
                }
                Projection::TupleField(index) => {
                    let TyKind::Tuple(tuple) = self.kind(ty) else {
                        return Err(self.fault(
                            FaultKind::Projection {
                                projection: "tuple field",
                            },
                            span,
                        ));
                    };
                    ty = self
                        .tcx
                        .tuple_element(tuple, *index as usize)
                        .ok_or_else(|| {
                            self.fault(
                                FaultKind::Projection {
                                    projection: "tuple field",
                                },
                                span,
                            )
                        })?;
                    path.push(Step::TupleField(*index as usize));
                }
                Projection::Index { local, constant } => {
                    let index = match constant {
                        Some(index) => *index,
                        None => {
                            let frame = self.frames.last().ok_or_else(|| {
                                self.fault(
                                    FaultKind::MissingLocal {
                                        local: local.index(),
                                    },
                                    span,
                                )
                            })?;
                            let slot =
                                *frame.locals.get(local.index() as usize).ok_or_else(|| {
                                    self.fault(
                                        FaultKind::MissingLocal {
                                            local: local.index(),
                                        },
                                        span,
                                    )
                                })?;
                            let value = self
                                .store
                                .read(slot)
                                .map_err(|kind| self.fault(kind, span))?;
                            value.bits()
                        }
                    };
                    ty = match self.kind(ty) {
                        TyKind::Array { element, .. } | TyKind::Slice { element } => element,
                        _ => {
                            return Err(self.fault(
                                FaultKind::Projection {
                                    projection: "index",
                                },
                                span,
                            ));
                        }
                    };
                    path.push(Step::Index(index));
                }
                Projection::UnionField(field) => {
                    let TyKind::Adt { adt, args } = self.kind(ty) else {
                        return Err(self.fault(
                            FaultKind::Projection {
                                projection: "union field",
                            },
                            span,
                        ));
                    };
                    if !self.tcx.adt(adt).is_union() {
                        return Err(self.fault(
                            FaultKind::Projection {
                                projection: "union field",
                            },
                            span,
                        ));
                    }
                    ty = self.tcx.field_ty(adt, args, *field).ok_or_else(|| {
                        self.fault(
                            FaultKind::Projection {
                                projection: "union field",
                            },
                            span,
                        )
                    })?;
                    path.push(Step::UnionField(*field));
                }
                Projection::Deref | Projection::RawDeref => {
                    let resolved = Resolved {
                        alloc,
                        path: std::mem::take(&mut path),
                        ty,
                    };
                    let value = self.read_resolved(&resolved, span)?;
                    let (target, offset, pointee) = match value {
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
                        } => (target, offset, pointee),
                        ConstValue::RawSlice { .. } | ConstValue::Slice { .. } => {
                            return Err(self.unsupported(
                                "dereference of a fat pointer (slices are not loaded)",
                                span,
                            ));
                        }
                        _ => return Err(self.fault(FaultKind::NotAPointer, span)),
                    };
                    if offset != 0 {
                        return Err(self.unsupported(
                            "pointer with a nonzero byte offset (places are structural)",
                            span,
                        ));
                    }
                    alloc = target;
                    ty = pointee;
                }
            }
        }
        Ok(Resolved { alloc, path, ty })
    }

    /// Reads the value a resolved place names.
    pub(crate) fn read_resolved(
        &self,
        resolved: &Resolved,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let root = self
            .store
            .read(resolved.alloc)
            .map_err(|kind| self.fault(kind, span))?;
        read_at(root, &resolved.path)
            .cloned()
            .map_err(|kind| self.fault(kind, span))
    }

    /// Writes a value to a resolved place.
    pub(crate) fn write_resolved(
        &mut self,
        resolved: &Resolved,
        value: ConstValue,
        span: Span,
    ) -> Result<(), VmError> {
        if resolved.path.is_empty() {
            self.store
                .write(resolved.alloc, value)
                .map_err(|kind| self.fault(kind, span))?;
            return Ok(());
        }
        let root = self
            .store
            .read(resolved.alloc)
            .map_err(|kind| self.fault(kind, span))?
            .clone();
        let mut root = root;
        write_at(&mut root, &resolved.path, value).map_err(|kind| self.fault(kind, span))?;
        self.store
            .write(resolved.alloc, root)
            .map_err(|kind| self.fault(kind, span))
    }

    /// Moves the value out of a resolved place.
    pub(crate) fn take_resolved(
        &mut self,
        resolved: &Resolved,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        if resolved.path.is_empty() {
            return self
                .store
                .take(resolved.alloc)
                .map_err(|kind| self.fault(kind, span));
        }
        let value = self.read_resolved(resolved, span)?;
        // Leaving a hole would need an uninitialized marker per path; the VM
        // reports the read as a move and keeps the tree shape intact.
        Ok(value)
    }
}
