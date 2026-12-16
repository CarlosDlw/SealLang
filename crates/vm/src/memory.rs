//! Typed access to the heap's bytes, laid out exactly as code generation does.
//!
//! A region is bytes; a place inside it is a byte offset and a type. Reading and
//! writing go through `seal-layout`, so the offsets are the ones the backend uses
//! and an aggregate keeps its declared shape: declaration order, per-field
//! alignment, an enum's tag followed by its payload, and a union's members
//! overlapping at offset zero.
//!
//! Anything the layout cannot describe — an unsized pointee, a trait object, a
//! function pointer — is an explicit failure rather than a guess. A reference to
//! a frame local cannot be stored here either: a slot is a typed tree, not a byte
//! range, so it has no address to write down.

use seal_interp::ConstValue;
use seal_layout::LayoutCtxt;
use seal_span::Span;
use seal_ty::{RawPtrKind, TyId, TyKind};

use crate::error::{FaultKind, VmError};
use crate::heap::{HeapFault, HeapPointer};
use crate::interp::Machine;
use crate::store::shape;

impl Machine<'_> {
    /// Reads the value of `ty` at `offset` inside the region `base`.
    pub(crate) fn load_bytes(
        &self,
        base: HeapPointer,
        offset: u64,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        match self.kind(ty) {
            TyKind::Bool => {
                let byte = self.read_bytes(base, offset, 1, span)?[0];
                match byte {
                    0 => Ok(ConstValue::Bool(false)),
                    1 => Ok(ConstValue::Bool(true)),
                    _ => Err(self.fault(FaultKind::InvalidBoolean { found: byte }, span)),
                }
            }
            TyKind::Char => {
                let bytes = self.read_bytes(base, offset, 4, span)?;
                let scalar = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                char::from_u32(scalar)
                    .map(ConstValue::Char)
                    .ok_or_else(|| self.fault(FaultKind::InvalidCharacter { found: scalar }, span))
            }
            TyKind::Int(_) | TyKind::Uint(_) => {
                let size = self.size_of_ty(ty, span)?;
                let bytes = self.read_bytes(base, offset, size, span)?;
                Ok(ConstValue::Int {
                    bits: read_integer(bytes),
                    ty,
                })
            }
            TyKind::Float(_) => {
                let size = self.size_of_ty(ty, span)?;
                let bytes = self.read_bytes(base, offset, size, span)?;
                Ok(ConstValue::Float {
                    bits: read_integer(bytes) as u64,
                    ty,
                })
            }
            TyKind::Unit | TyKind::Never => Ok(ConstValue::Unit),
            TyKind::Tuple(tuple) => {
                let layouts = self
                    .layouts()
                    .tuple_field_layouts(ty)
                    .map_err(|error| self.layout_fault(error, span))?;
                let mut elements = Vec::with_capacity(layouts.len());
                for (index, field) in layouts.iter().enumerate() {
                    let element = self
                        .env
                        .types()
                        .tuple_element(tuple, index)
                        .ok_or_else(|| self.projection_fault("tuple field", span))?;
                    elements.push(self.load_bytes(base, offset + field.offset, element, span)?);
                }
                Ok(ConstValue::Tuple(elements))
            }
            TyKind::Array { element, length } => {
                let Some(length) = self.env.types().const_to_u64(length) else {
                    return Err(self.unsupported("array length is not concrete", span));
                };
                let stride = self.size_of_ty(element, span)?;
                let mut elements = Vec::with_capacity(usize::try_from(length).unwrap_or(0));
                for index in 0..length {
                    elements.push(self.load_bytes(base, offset + index * stride, element, span)?);
                }
                Ok(ConstValue::Array(elements))
            }
            TyKind::Adt { adt, args, .. } => self.load_aggregate(base, offset, adt, args, span),
            TyKind::Ref { kind, pointee, .. } => {
                let (cell, at) = self.read_pointer_at(base, offset, span)?;
                Ok(ConstValue::Ref {
                    target: cell,
                    offset: at,
                    pointee,
                    kind,
                })
            }
            TyKind::RawPtr { kind, pointee } => {
                let (cell, at) = self.read_pointer_at(base, offset, span)?;
                Ok(ConstValue::RawPtr {
                    target: cell,
                    offset: at,
                    pointee,
                    mutable: matches!(kind, RawPtrKind::Mut),
                })
            }
            other => Err(self.unsupported(
                format!("loading `{other:?}` from the heap (only sized values are stored)"),
                span,
            )),
        }
    }

    /// Reads the discriminant of an enum stored at `offset` inside `base`.
    ///
    /// The tag sits at the start of the value and is read on its own, so reading
    /// it never decodes a payload the caller may have just released.
    pub(crate) fn load_tag(
        &self,
        base: HeapPointer,
        offset: u64,
        adt: seal_ty::AdtId,
        args: seal_ty::SubstsId,
        span: Span,
    ) -> Result<seal_ty::VariantIdx, VmError> {
        let layout = self
            .layouts()
            .enum_layout_with(adt, args)
            .map_err(|error| self.layout_fault(error, span))?;
        let bytes = self.read_bytes(base, offset, layout.tag.size(), span)?;
        let tag = u64::try_from(read_integer(bytes)).unwrap_or(u64::MAX);
        seal_ty::VariantIdx::from_u32(u32::try_from(tag).unwrap_or(u32::MAX))
            .ok_or_else(|| self.fault(FaultKind::InvalidVariant { found: tag }, span))
    }

    /// Writes `value`, which must have type `ty`, at `offset` inside `base`.
    pub(crate) fn store_bytes(
        &mut self,
        base: HeapPointer,
        offset: u64,
        ty: TyId,
        value: &ConstValue,
        span: Span,
    ) -> Result<(), VmError> {
        match (self.kind(ty), value) {
            (TyKind::Bool, ConstValue::Bool(flag)) => {
                self.write_bytes(base, offset, &[u8::from(*flag)], span)
            }
            (TyKind::Char, ConstValue::Char(character)) => {
                self.write_bytes(base, offset, &(*character as u32).to_le_bytes(), span)
            }
            (TyKind::Int(_) | TyKind::Uint(_), ConstValue::Int { bits, .. }) => {
                let size = self.size_of_ty(ty, span)?;
                self.write_bytes(base, offset, &bits.to_le_bytes()[..as_index(size)], span)
            }
            (TyKind::Float(_), ConstValue::Float { bits, .. }) => {
                let size = self.size_of_ty(ty, span)?;
                self.write_bytes(base, offset, &bits.to_le_bytes()[..as_index(size)], span)
            }
            (TyKind::Unit | TyKind::Never, ConstValue::Unit) => Ok(()),
            (TyKind::Tuple(tuple), ConstValue::Tuple(elements)) => {
                if self.env.types().tuple_len(tuple) != elements.len() {
                    return Err(self.shape_fault("tuple", shape(value), span));
                }
                let layouts = self
                    .layouts()
                    .tuple_field_layouts(ty)
                    .map_err(|error| self.layout_fault(error, span))?;
                for (index, element) in elements.iter().enumerate() {
                    let element_ty = self
                        .env
                        .types()
                        .tuple_element(tuple, index)
                        .ok_or_else(|| self.projection_fault("tuple field", span))?;
                    self.store_bytes(
                        base,
                        offset + layouts[index].offset,
                        element_ty,
                        element,
                        span,
                    )?;
                }
                Ok(())
            }
            (TyKind::Array { element, length }, ConstValue::Array(elements)) => {
                let Some(length) = self.env.types().const_to_u64(length) else {
                    return Err(self.unsupported("array length is not concrete", span));
                };
                if elements.len() as u64 != length {
                    return Err(self.shape_fault("array", shape(value), span));
                }
                let stride = self.size_of_ty(element, span)?;
                for (index, value) in elements.iter().enumerate() {
                    self.store_bytes(base, offset + index as u64 * stride, element, value, span)?;
                }
                Ok(())
            }
            (TyKind::Adt { adt, args, .. }, _) => {
                self.store_aggregate(base, offset, adt, args, value, span)
            }
            (
                TyKind::Ref { pointee, .. },
                ConstValue::Ref {
                    target, offset: at, ..
                },
            ) => self.write_pointer_at(base, offset, *target, *at, pointee, span),
            (
                TyKind::RawPtr { pointee, .. },
                ConstValue::RawPtr {
                    target, offset: at, ..
                },
            ) => self.write_pointer_at(base, offset, *target, *at, pointee, span),
            (_, found) => Err(self.shape_fault("store", shape(found), span)),
        }
    }

    fn load_aggregate(
        &self,
        base: HeapPointer,
        offset: u64,
        adt: seal_ty::AdtId,
        args: seal_ty::SubstsId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let declaration = self.env.types().adt(adt);
        if declaration.is_union() {
            let field = declaration
                .fields
                .first()
                .ok_or_else(|| self.projection_fault("union field", span))?;
            let field_ty =
                crate::projection::union_field_of(self.env.types(), adt, args, field.def)
                    .ok_or_else(|| self.projection_fault("union field", span))?;
            let value = self.load_bytes(base, offset, field_ty, span)?;
            return Ok(ConstValue::Union {
                adt: declaration.def,
                args,
                field: field.def,
                value: Box::new(value),
            });
        }
        if declaration.is_enum() {
            let layout = self
                .layouts()
                .enum_layout_with(adt, args)
                .map_err(|error| self.layout_fault(error, span))?;
            let tag_size = layout.tag.size();
            let bytes = self.read_bytes(base, offset, tag_size, span)?;
            let tag = u64::try_from(read_integer(bytes)).unwrap_or(u64::MAX);
            let position = usize::try_from(tag).unwrap_or(usize::MAX);
            let variant = declaration
                .variants
                .get(position)
                .ok_or_else(|| self.fault(FaultKind::InvalidVariant { found: tag }, span))?;
            let variant_layout = layout
                .variants
                .get(position)
                .ok_or_else(|| self.fault(FaultKind::InvalidVariant { found: tag }, span))?;
            let index = seal_ty::VariantIdx::from_u32(u32::try_from(tag).unwrap_or(u32::MAX))
                .ok_or_else(|| self.fault(FaultKind::InvalidVariant { found: tag }, span))?;
            let mut fields = Vec::with_capacity(variant.fields.len());
            for (field_index, field) in variant.fields.iter().enumerate() {
                let field_ty = self
                    .env
                    .types()
                    .variant_field_ty(adt, args, index, field.def)
                    .ok_or_else(|| self.projection_fault("variant field", span))?;
                let field_offset = variant_layout.fields[field_index].offset;
                fields.push((
                    field.def,
                    self.load_bytes(base, offset + field_offset, field_ty, span)?,
                ));
            }
            return Ok(ConstValue::Variant {
                adt: declaration.def,
                variant: index,
                args,
                fields,
            });
        }
        let layouts = self
            .layouts()
            .field_layouts_with(adt, args)
            .map_err(|error| self.layout_fault(error, span))?;
        let mut fields = Vec::with_capacity(declaration.fields.len());
        for (index, field) in declaration.fields.iter().enumerate() {
            let field_ty = self
                .env
                .types()
                .field_ty(adt, args, field.def)
                .ok_or_else(|| self.projection_fault("field", span))?;
            fields.push((
                field.def,
                self.load_bytes(base, offset + layouts[index].offset, field_ty, span)?,
            ));
        }
        Ok(ConstValue::Struct {
            adt: declaration.def,
            args,
            fields,
        })
    }

    fn store_aggregate(
        &mut self,
        base: HeapPointer,
        offset: u64,
        adt: seal_ty::AdtId,
        args: seal_ty::SubstsId,
        value: &ConstValue,
        span: Span,
    ) -> Result<(), VmError> {
        let declaration = self.env.types().adt(adt);
        match value {
            ConstValue::Union {
                field,
                value: active,
                ..
            } => {
                let field_ty =
                    crate::projection::union_field_of(self.env.types(), adt, args, *field)
                        .ok_or_else(|| self.projection_fault("union field", span))?;
                self.store_bytes(base, offset, field_ty, active, span)
            }
            ConstValue::Variant {
                variant, fields, ..
            } if declaration.is_enum() => {
                let layout = self
                    .layouts()
                    .enum_layout_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                let tag = variant.index() as u64;
                let tag_size = layout.tag.size();
                self.write_bytes(base, offset, &tag.to_le_bytes()[..as_index(tag_size)], span)?;
                let variant_layout = layout
                    .variants
                    .get(variant.index() as usize)
                    .ok_or_else(|| self.fault(FaultKind::InvalidVariant { found: tag }, span))?;
                for (index, (def, field_value)) in fields.iter().enumerate() {
                    let field_ty = self
                        .env
                        .types()
                        .variant_field_ty(adt, args, *variant, *def)
                        .ok_or_else(|| self.projection_fault("variant field", span))?;
                    let field_offset = variant_layout
                        .fields
                        .get(index)
                        .ok_or_else(|| self.projection_fault("variant field", span))?
                        .offset;
                    self.store_bytes(base, offset + field_offset, field_ty, field_value, span)?;
                }
                Ok(())
            }
            ConstValue::Struct { fields, .. } => {
                let layouts = self
                    .layouts()
                    .field_layouts_with(adt, args)
                    .map_err(|error| self.layout_fault(error, span))?;
                if fields.len() != declaration.fields.len() {
                    return Err(self.shape_fault("struct", shape(value), span));
                }
                for (index, (def, field_value)) in fields.iter().enumerate() {
                    let field_ty = self
                        .env
                        .types()
                        .field_ty(adt, args, *def)
                        .ok_or_else(|| self.projection_fault("field", span))?;
                    self.store_bytes(
                        base,
                        offset + layouts[index].offset,
                        field_ty,
                        field_value,
                        span,
                    )?;
                }
                Ok(())
            }
            _ => Err(self.shape_fault("aggregate", shape(value), span)),
        }
    }

    /// Reads the pointer stored at a byte offset and names what it points at.
    fn read_pointer_at(
        &self,
        base: HeapPointer,
        offset: u64,
        span: Span,
    ) -> Result<(seal_interp::AllocId, u64), VmError> {
        let at = base.offset_by(as_delta(offset));
        match self.store.heap().read_pointer(at) {
            Ok(crate::heap::Pointee::Region(target)) => {
                let cell = self
                    .store
                    .cell_of_region(target.region())
                    .ok_or_else(|| self.fault(FaultKind::InvalidPlace, span))?;
                Ok((cell, target.offset()))
            }
            Ok(crate::heap::Pointee::Address { cell, offset }) => Ok((cell, offset)),
            Err(fault) => Err(self.heap_fault(fault, span)),
        }
    }

    fn write_pointer_at(
        &mut self,
        base: HeapPointer,
        offset: u64,
        target: seal_interp::AllocId,
        target_offset: u64,
        _pointee: TyId,
        span: Span,
    ) -> Result<(), VmError> {
        let at = base.offset_by(as_delta(offset));
        let result = match self.store.heap_of(target) {
            Some(region) => self
                .store
                .heap_mut()
                .write_pointer(at, region.offset_by(as_delta(target_offset))),
            // An address with no storage is still a pointer value: it keeps the
            // cell that carries it, so reading it back yields the same pointer.
            None => match self.store.address_of(target) {
                Some(address) => self.store.heap_mut().write_address(
                    at,
                    target,
                    address.wrapping_add(target_offset),
                    target_offset,
                ),
                None => {
                    return Err(
                        self.unsupported("storing a reference to a frame local in the heap", span)
                    );
                }
            },
        };
        match result {
            Ok(()) => Ok(()),
            Err(fault) => Err(self.heap_fault(fault, span)),
        }
    }

    fn read_bytes(
        &self,
        base: HeapPointer,
        offset: u64,
        length: u64,
        span: Span,
    ) -> Result<&[u8], VmError> {
        let at = base.offset_by(as_delta(offset));
        self.store
            .heap()
            .read(at, length)
            .map_err(|fault| self.heap_fault(fault, span))
    }

    fn write_bytes(
        &mut self,
        base: HeapPointer,
        offset: u64,
        bytes: &[u8],
        span: Span,
    ) -> Result<(), VmError> {
        let at = base.offset_by(as_delta(offset));
        let result = self.store.heap_mut().write(at, bytes);
        match result {
            Ok(()) => Ok(()),
            Err(fault) => Err(self.heap_fault(fault, span)),
        }
    }

    /// Returns the size of `ty`.
    pub(crate) fn size_of_ty(&self, ty: TyId, span: Span) -> Result<u64, VmError> {
        self.layouts()
            .layout_of(ty)
            .map(|layout| layout.size())
            .map_err(|error| self.layout_fault(error, span))
    }

    pub(crate) fn layouts(&self) -> LayoutCtxt<'_> {
        LayoutCtxt::new(self.env.types(), self.pointer_width)
    }

    pub(crate) fn heap_fault(&self, fault: HeapFault, span: Span) -> VmError {
        self.fault(FaultKind::Heap(fault), span)
    }

    pub(crate) fn layout_fault(&self, error: seal_layout::LayoutError, span: Span) -> VmError {
        self.fault(
            FaultKind::Layout {
                message: error.to_string(),
            },
            span,
        )
    }

    pub(crate) fn projection_fault(&self, projection: &'static str, span: Span) -> VmError {
        self.fault(FaultKind::Projection { projection }, span)
    }

    pub(crate) fn shape_fault(
        &self,
        operation: &'static str,
        found: &'static str,
        span: Span,
    ) -> VmError {
        self.fault(FaultKind::ValueShape { operation, found }, span)
    }
}

fn read_integer(bytes: &[u8]) -> u128 {
    let mut buffer = [0u8; 16];
    let length = bytes.len().min(16);
    buffer[..length].copy_from_slice(&bytes[..length]);
    u128::from_le_bytes(buffer)
}

fn as_index(size: u64) -> usize {
    usize::try_from(size).unwrap_or(usize::MAX)
}

fn as_delta(offset: u64) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}
