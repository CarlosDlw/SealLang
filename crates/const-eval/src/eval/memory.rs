//! Place resolution, projection, and allocation access.

use super::*;

/// Whether a place is resolved for reading or for writing.
///
/// The distinction matters for a union: reading a field exists at compile time
/// only when that field is active, while writing one selects it. A write still
/// reads every projection before its destination, so the last step is the only
/// one that may select an inactive field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaceAccess {
    Read,
    Write,
}

impl<'a> Interpreter<'a> {
    pub(super) fn resolve_place(
        &mut self,
        place: &Place,
        span: Span,
        access: PlaceAccess,
    ) -> Result<ResolvedPlace, EvalError> {
        let (alloc, ty) = match place.root {
            PlaceRoot::Local(local) => {
                let frame = self.frames.last().ok_or_else(|| {
                    self.error(EvalErrorKind::Internal("no frame for place".into()), span)
                })?;
                let alloc = *frame.locals.get(local.index() as usize).ok_or_else(|| {
                    self.error(
                        EvalErrorKind::Internal("local has no allocation".into()),
                        span,
                    )
                })?;
                (alloc, self.memory[alloc].ty)
            }
            PlaceRoot::Static(def) => {
                // An external static has no initializer in this program; its
                // value is chosen by the linked C code.
                if self.hir.is_extern_static(def) {
                    return Err(self.error(EvalErrorKind::ExternStatic, span));
                }
                let alloc = self.ensure_static(def, span)?;
                (alloc, self.memory[alloc].ty)
            }
            PlaceRoot::Const(def) => {
                return self.internal(
                    format!(
                        "const `{}` reached evaluation as a place",
                        self.def_name(def)
                    ),
                    span,
                );
            }
        };
        let mut resolved = ResolvedPlace::at(alloc, ty);
        let last = place.projections.len().saturating_sub(1);
        for (index, projection) in place.projections.iter().enumerate() {
            match projection {
                Projection::Field(field) => self.project_field(&mut resolved, *field, span)?,
                Projection::VariantField { variant, field } => {
                    self.project_variant_field(&mut resolved, *variant, *field, span)?
                }
                Projection::UnionField(field) => {
                    let step = match access {
                        PlaceAccess::Write if index == last => PlaceAccess::Write,
                        PlaceAccess::Read | PlaceAccess::Write => PlaceAccess::Read,
                    };
                    self.project_union_field(&mut resolved, *field, step, span)?
                }
                Projection::TupleField(index) => {
                    self.project_tuple_field(&mut resolved, *index, span)?
                }
                Projection::Index { local, constant } => {
                    let index = match constant {
                        Some(index) => *index,
                        None => self.read_local(*local, span)?.bits(),
                    };
                    self.project_index(&mut resolved, index, span)?;
                }
                Projection::Deref | Projection::RawDeref => {
                    self.project_deref(&mut resolved, span)?
                }
            }
        }
        Ok(resolved)
    }

    pub(super) fn project_field(
        &mut self,
        resolved: &mut ResolvedPlace,
        field: DefId,
        span: Span,
    ) -> Result<(), EvalError> {
        let TyKind::Adt { adt, args, .. } = self.tcx.kind(resolved.ty) else {
            return self.internal("field projection on a non-aggregate", span);
        };
        let declaration = self.tcx.adt(adt);
        let index = declaration
            .fields
            .iter()
            .position(|candidate| candidate.def == field)
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("field is not part of its struct".into()),
                    span,
                )
            })?;
        let field_layout = self
            .layout
            .field_layout_with(adt, args, index)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        let field_ty = self
            .tcx
            .field_ty(adt, args, field)
            .ok_or_else(|| self.error(EvalErrorKind::Internal("field has no type".into()), span))?;
        resolved.offset = resolved.offset.saturating_add(field_layout.offset);
        resolved.ty = field_ty;
        resolved.path.push(PathStep::Field(index));
        Ok(())
    }

    /// Projects a union field.
    ///
    /// A constant stores the active member and nothing else, so reading another
    /// field would have no value to return. `unsafe` grants no reprieve here:
    /// the bytes the program would reinterpret were never written. A write is
    /// different: selecting another field is exactly what it does, and the
    /// evaluator replaces the stored member afterwards.
    pub(super) fn project_union_field(
        &mut self,
        resolved: &mut ResolvedPlace,
        field: DefId,
        access: PlaceAccess,
        span: Span,
    ) -> Result<(), EvalError> {
        let TyKind::Adt { adt, args, .. } = self.tcx.kind(resolved.ty) else {
            return self.internal("union field projection on a non-aggregate", span);
        };
        if !self.tcx.adt(adt).is_union() {
            return self.internal("union field projection on a non-union", span);
        }
        let Some(field_ty) = self.tcx.field_ty(adt, args, field) else {
            return self.internal("union field has no type", span);
        };
        if access == PlaceAccess::Read {
            let active = match self.read_place_raw(resolved, span)? {
                ConstValue::Union { field, .. } => Some(field),
                _ => None,
            };
            if active != Some(field) {
                let requested = self.def_name(field).to_owned();
                let active = active.map(|active| self.def_name(active).to_owned());
                return Err(self.error(
                    EvalErrorKind::UnionInactiveField { requested, active },
                    span,
                ));
            }
        }
        // Every union field starts at offset zero, so the base address does not
        // move; only the selected type and the active-field step change.
        resolved.ty = field_ty;
        resolved.path.push(PathStep::UnionField(field));
        Ok(())
    }

    pub(super) fn project_variant_field(
        &mut self,
        resolved: &mut ResolvedPlace,
        variant: VariantIdx,
        field: DefId,
        span: Span,
    ) -> Result<(), EvalError> {
        let TyKind::Adt { adt, args, .. } = self.tcx.kind(resolved.ty) else {
            return self.internal("variant field projection on a non-aggregate", span);
        };
        let index = place::variant_field_index(self.tcx, adt, variant, field).ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("field is not part of its variant".into()),
                span,
            )
        })?;
        let layout = self
            .layout
            .enum_layout_with(adt, args)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        let field_layout = layout
            .variants
            .get(variant.index() as usize)
            .and_then(|variant| variant.fields.get(index))
            .copied()
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("variant has no such field layout".into()),
                    span,
                )
            })?;
        let field_ty = self
            .tcx
            .variant_field_ty(adt, args, variant, field)
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("variant field has no type".into()),
                    span,
                )
            })?;
        resolved.offset = resolved.offset.saturating_add(field_layout.offset);
        resolved.ty = field_ty;
        resolved.path.push(PathStep::VariantField(index));
        Ok(())
    }

    pub(super) fn project_tuple_field(
        &mut self,
        resolved: &mut ResolvedPlace,
        index: u32,
        span: Span,
    ) -> Result<(), EvalError> {
        let layouts = self
            .layout
            .tuple_field_layouts(resolved.ty)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        let field_layout = layouts.get(index as usize).copied().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("tuple has no such element".into()),
                span,
            )
        })?;
        let TyKind::Tuple(tuple) = self.tcx.kind(resolved.ty) else {
            return self.internal("tuple projection on a non-tuple", span);
        };
        let ty = self
            .tcx
            .tuple_element(tuple, index as usize)
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("tuple element has no type".into()),
                    span,
                )
            })?;
        resolved.offset = resolved.offset.saturating_add(field_layout.offset);
        resolved.ty = ty;
        resolved.path.push(PathStep::TupleField(index as usize));
        Ok(())
    }

    pub(super) fn project_index(
        &mut self,
        resolved: &mut ResolvedPlace,
        index: u64,
        span: Span,
    ) -> Result<(), EvalError> {
        if let Some(element) = resolved.slice {
            let length = resolved.slice_len.unwrap_or(0);
            if index >= length {
                return Err(self.error(EvalErrorKind::IndexOutOfBounds { index, length }, span));
            }
            let size = self
                .layout
                .layout_of(element)
                .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?
                .size();
            resolved.offset = resolved.offset.saturating_add(index.saturating_mul(size));
            resolved.ty = element;
            resolved.slice = None;
            resolved.slice_len = None;
            resolved.path = self.locate_path(resolved.alloc, resolved.offset, element, span)?;
            return Ok(());
        }
        let TyKind::Array { element, length } = self.tcx.kind(resolved.ty) else {
            return self.internal("index projection on a non-array", span);
        };
        let Some(length) = self.tcx.const_to_u64(length) else {
            return self.internal("array length is not concrete", span);
        };
        if index >= length {
            return Err(self.error(EvalErrorKind::IndexOutOfBounds { index, length }, span));
        }
        let size = self
            .layout
            .layout_of(element)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?
            .size();
        resolved.offset = resolved.offset.saturating_add(index.saturating_mul(size));
        resolved.ty = element;
        resolved.path.push(PathStep::Index(index as usize));
        Ok(())
    }

    pub(super) fn project_deref(
        &mut self,
        resolved: &mut ResolvedPlace,
        span: Span,
    ) -> Result<(), EvalError> {
        let value = self.read_place_raw(resolved, span)?;
        match value {
            ConstValue::Ref {
                target,
                offset,
                pointee,
                ..
            } => {
                resolved.alloc = target;
                resolved.offset = resolved.offset.saturating_add(offset);
                resolved.ty = pointee;
                resolved.slice = None;
                resolved.path = self.locate_path(target, resolved.offset, pointee, span)?;
            }
            ConstValue::Slice {
                target,
                offset,
                length,
                element,
            } => {
                resolved.alloc = target;
                resolved.offset = resolved.offset.saturating_add(offset);
                resolved.ty = self.tcx.slice_ty(element);
                resolved.slice = Some(element);
                resolved.slice_len = Some(length);
                resolved.path = self.locate_path(target, resolved.offset, element, span)?;
            }
            ConstValue::RawPtr {
                target,
                offset,
                pointee,
                ..
            } => {
                self.check_raw_extent(target, offset, pointee, span)?;
                resolved.alloc = target;
                resolved.offset = offset;
                resolved.ty = pointee;
                resolved.slice = None;
                resolved.path = self.raw_locate_path(target, offset, pointee, span)?;
            }
            ConstValue::RawSlice {
                target,
                offset,
                length,
                element,
                ..
            } => {
                let layout = self.layout.layout_of(element).map_err(|error| {
                    self.error(EvalErrorKind::Internal(error.to_string()), span)
                })?;
                if layout.align() > 1 && offset % layout.align() != 0 {
                    return Err(self.error(EvalErrorKind::RawPointerAccess, span));
                }
                let size = layout.size();
                let extent = length
                    .checked_mul(size)
                    .ok_or_else(|| self.error(EvalErrorKind::RawPointerAccess, span))?;
                let allocation = &self.memory[target];
                if offset > allocation.size || extent > allocation.size.saturating_sub(offset) {
                    return Err(self.error(EvalErrorKind::RawPointerAccess, span));
                }
                resolved.alloc = target;
                resolved.offset = offset;
                resolved.ty = self.tcx.slice_ty(element);
                resolved.slice = Some(element);
                resolved.slice_len = Some(length);
                resolved.path = self.raw_locate_path(target, offset, element, span)?;
            }
            ConstValue::RawStr { .. }
            | ConstValue::RawStrData { .. }
            | ConstValue::RawDyn { .. }
            | ConstValue::Int { .. } => {
                return Err(self.error(EvalErrorKind::RawPointerAccess, span));
            }
            other => {
                return self.internal(
                    format!("dereference of a non-reference value {other:?}"),
                    span,
                );
            }
        }
        Ok(())
    }

    /// Rejects a raw pointer whose pointee does not fit in its allocation.
    fn check_raw_extent(
        &self,
        target: AllocId,
        offset: u64,
        pointee: TyId,
        span: Span,
    ) -> Result<(), EvalError> {
        let layout = self
            .layout
            .layout_of(pointee)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        if layout.align() > 1 && offset % layout.align() != 0 {
            return Err(self.error(EvalErrorKind::RawPointerAccess, span));
        }
        let size = layout.size();
        let allocation = &self.memory[target];
        if offset > allocation.size || size > allocation.size - offset {
            return Err(self.error(EvalErrorKind::RawPointerAccess, span));
        }
        Ok(())
    }

    /// Locates a raw pointer's pointee without turning an invalid access into an
    /// internal invariant failure.
    fn raw_locate_path(
        &self,
        alloc: AllocId,
        offset: u64,
        pointee: TyId,
        span: Span,
    ) -> Result<Vec<PathStep>, EvalError> {
        let allocation = &self.memory[alloc];
        let value = allocation
            .value
            .as_ref()
            .ok_or_else(|| self.error(EvalErrorKind::RawPointerAccess, span))?;
        place::locate_view(
            self.tcx,
            &self.layout,
            value,
            allocation.ty,
            pointee,
            offset,
        )
        .ok_or_else(|| self.error(EvalErrorKind::RawPointerAccess, span))
    }

    pub(super) fn locate_path(
        &self,
        alloc: AllocId,
        offset: u64,
        view: TyId,
        span: Span,
    ) -> Result<Vec<PathStep>, EvalError> {
        let allocation = &self.memory[alloc];
        let value = allocation.value.as_ref().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("dereference of an uninitialized allocation".into()),
                span,
            )
        })?;
        place::locate_view(self.tcx, &self.layout, value, allocation.ty, view, offset).ok_or_else(
            || {
                self.error(
                    EvalErrorKind::Internal(format!(
                        "no value starts at byte offset {offset} in an allocation"
                    )),
                    span,
                )
            },
        )
    }

    pub(super) fn ensure_static(&mut self, def: DefId, span: Span) -> Result<AllocId, EvalError> {
        if let Some(alloc) = self.static_allocs.get(&def).copied() {
            return Ok(alloc);
        }
        match self.states.get(&Key::Def(def)) {
            Some(EvalState::Done) | Some(EvalState::Visiting) => {
                return self.internal("static has no allocation", span);
            }
            Some(EvalState::Failed) => {
                return self.internal("dependency failed to evaluate", span);
            }
            None => {}
        }
        self.record_dependency(def, DependencyKind::Address);
        self.eval_key(Key::Def(def))?;
        self.static_allocs.get(&def).copied().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("static evaluation produced no allocation".into()),
                span,
            )
        })
    }

    pub(super) fn read_place_raw(
        &self,
        resolved: &ResolvedPlace,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let allocation = &self.memory[resolved.alloc];
        let root = allocation.value.as_ref().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("read of an uninitialized allocation".into()),
                span,
            )
        })?;
        place::read_at(root, &resolved.path)
            .cloned()
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("place path does not match the value".into()),
                    span,
                )
            })
    }

    pub(super) fn read_place(
        &self,
        resolved: &ResolvedPlace,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        self.read_place_raw(resolved, span)
    }

    pub(super) fn write_place(
        &mut self,
        resolved: &ResolvedPlace,
        value: ConstValue,
        span: Span,
    ) -> Result<(), EvalError> {
        if !self.memory[resolved.alloc].mutable {
            return self.internal("write through an immutable allocation", span);
        }
        let allocation = &mut self.memory[resolved.alloc];
        if resolved.path.is_empty() && allocation.value.is_none() {
            allocation.value = Some(value);
            return Ok(());
        }
        let written = match allocation.value.as_mut() {
            Some(root) => place::write_at(root, &resolved.path, value),
            None => false,
        };
        if written {
            Ok(())
        } else {
            self.internal("write to an invalid place", span)
        }
    }
}
