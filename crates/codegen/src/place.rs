//! Place address computation.
//!
//! A place carries a data address and, for an unsized pointee, one metadata
//! word. Projections that stay inside a prefix keep only the data address;
//! projections through a fat pointer or into a slice preserve the metadata the
//! language type requires.

use inkwell::builder::{Builder, BuilderError};
use inkwell::values::{BasicValueEnum, PointerValue};
use seal_llvm_ffi::gep;
use seal_mir::{Place, Projection};
use seal_ty::{PointerMetadata, TyId, TyKind};

use crate::error::CodegenError;
use crate::function::FunctionLowerer;
use crate::types::{TypeMapper, erased_field_type};

/// The address and metadata of a projected place.
///
/// `ty` is the place type after every projection. `metadata` is present exactly
/// when that type needs a fat pointer representation.
pub(crate) struct PlaceParts<'ctx> {
    pub(crate) data: PointerValue<'ctx>,
    pub(crate) metadata: Option<BasicValueEnum<'ctx>>,
    pub(crate) ty: TyId,
}

/// Builds a fat pointer from its data and metadata words.
///
/// Shared by function lowering and drop glue, so a destructor call and a
/// coercion construct the exact same `{ data, metadata }` struct.
pub(crate) fn build_fat_pointer_value<'ctx>(
    builder: &Builder<'ctx>,
    mapper: &TypeMapper<'ctx>,
    ty: TyId,
    data: PointerValue<'ctx>,
    metadata: BasicValueEnum<'ctx>,
    data_name: &str,
    metadata_name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let build = |result: Result<inkwell::values::AggregateValueEnum<'ctx>, BuilderError>,
                 operation: &str| {
        result
            .map_err(|error| CodegenError::internal(format!("cannot build {operation}: {error:?}")))
            .and_then(|value| match value {
                inkwell::values::AggregateValueEnum::StructValue(value) => Ok(value),
                other => Err(CodegenError::internal(format!(
                    "fat pointer construction produced {other:?}"
                ))),
            })
    };
    let fat_type = mapper.basic(ty)?.into_struct_type();
    let fat = fat_type.get_undef();
    let fat = build(
        builder.build_insert_value(fat, data, 0, data_name),
        data_name,
    )?;
    let fat = build(
        builder.build_insert_value(fat, metadata, 1, metadata_name),
        metadata_name,
    )?;
    Ok(fat.into())
}

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Computes the address and metadata of `place`.
    ///
    /// A local root is a stack slot and a static root is the address of its
    /// global. A const root never reaches code generation: MIR materializes it
    /// into a temporary, so a const root here is an invariant violation.
    pub(crate) fn place_parts(&self, place: &Place) -> Result<PlaceParts<'ctx>, CodegenError> {
        let (mut data, mut ty) = match place.root {
            seal_mir::PlaceRoot::Local(local) => (self.alloca(local), self.local_type(local)),
            seal_mir::PlaceRoot::Static(def) => {
                if let Some((global, ty)) = self.externals.static_global(def) {
                    (global.as_pointer_value(), ty)
                } else {
                    let ty = self.globals.static_type(def).ok_or_else(|| {
                        CodegenError::internal(format!(
                            "static {def:?} has no declared global during code generation"
                        ))
                    })?;
                    (self.globals.static_pointer(def)?, ty)
                }
            }
            seal_mir::PlaceRoot::Const(def) => {
                return Err(CodegenError::internal(format!(
                    "place rooted at const {def:?} was not materialized into a temporary"
                )));
            }
        };
        let mut metadata = None;
        for projection in &place.projections {
            match projection {
                Projection::Deref | Projection::RawDeref => {
                    let pointee = match self.tcx.kind(ty) {
                        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => pointee,
                        other => {
                            return Err(CodegenError::internal(format!(
                                "cannot dereference `{other:?}` during code generation"
                            )));
                        }
                    };
                    let pointer_type = self.mapper.basic(ty)?;
                    let pointer = self.build(
                        self.builder.build_load(pointer_type, data, "dereference"),
                        "reference load",
                    )?;
                    let (next_data, next_metadata) = self.pointer_parts(pointer, pointee)?;
                    data = next_data;
                    metadata = next_metadata;
                    ty = pointee;
                }
                Projection::Field(field) => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a field from `{ty:?}` during code generation"
                        )));
                    };
                    let definition = self.tcx.adt(adt);
                    let index = definition
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "field {field:?} does not belong to aggregate {adt:?}"
                            ))
                        })?;
                    if metadata.is_some() || self.tcx.is_custom_dst(ty) {
                        let dst = self.mapper.dst_layout(adt, args)?;
                        if index < dst.tail_field {
                            data = self.offset_ptr(data, dst.prefix_fields[index].offset)?;
                            metadata = None;
                        } else if index == dst.tail_field {
                            let word = metadata.ok_or_else(|| {
                                CodegenError::internal(format!(
                                    "the custom DST place for `{ty:?}` has no metadata word"
                                ))
                            })?;
                            data = self.dynamic_tail_offset(data, &dst, word)?;
                        } else {
                            return Err(CodegenError::internal(format!(
                                "field index {index} is outside the custom DST `{ty:?}`"
                            )));
                        }
                    } else {
                        let struct_type = self.mapper.adt(adt, args)?;
                        data = self.build(
                            self.builder
                                .build_struct_gep(struct_type, data, index as u32, "field"),
                            "field projection",
                        )?;
                    }
                    ty = erased_field_type(self.tcx, definition.fields[index].ty, args);
                }
                Projection::UnionField(field) => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a union field from `{ty:?}` during code generation"
                        )));
                    };
                    if metadata.is_some() {
                        return Err(CodegenError::internal(format!(
                            "cannot project a union field from the unsized type `{ty:?}`"
                        )));
                    }
                    let definition = self.tcx.adt(adt);
                    if !definition.is_union() {
                        return Err(CodegenError::internal(format!(
                            "union field {field:?} was projected from the non-union {adt:?}"
                        )));
                    }
                    let index = definition
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "field {field:?} does not belong to union {adt:?}"
                            ))
                        })?;
                    // Every union field starts at offset zero, and the payload
                    // is the second member of the pair declared by `adt`. The
                    // pointer stays at the union base, whose alignment the
                    // anchor member already guarantees.
                    ty = erased_field_type(self.tcx, definition.fields[index].ty, args);
                }
                Projection::TupleField(index) => {
                    let TyKind::Tuple(tuple) = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a tuple element from `{ty:?}` during code generation"
                        )));
                    };
                    if metadata.is_some() {
                        return Err(CodegenError::internal(format!(
                            "cannot project a tuple element from the unsized type `{ty:?}`"
                        )));
                    }
                    let element =
                        self.tcx
                            .tuple_element(tuple, *index as usize)
                            .ok_or_else(|| {
                                CodegenError::internal(format!(
                                    "tuple element {index} is outside {ty:?}"
                                ))
                            })?;
                    let tuple_type = self.mapper.basic(ty)?.into_struct_type();
                    data = self.build(
                        self.builder
                            .build_struct_gep(tuple_type, data, *index, "tuple element"),
                        "tuple element projection",
                    )?;
                    ty = element;
                }
                Projection::VariantField { variant, field } => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project an enum field from `{ty:?}` during code generation"
                        )));
                    };
                    if metadata.is_some() {
                        return Err(CodegenError::internal(format!(
                            "cannot project an enum field from the unsized type `{ty:?}`"
                        )));
                    }
                    let definition = self.tcx.adt(adt);
                    let variant_def = definition.variant(*variant).ok_or_else(|| {
                        CodegenError::internal(format!(
                            "variant {variant:?} does not belong to enum {adt:?}"
                        ))
                    })?;
                    let index = variant_def
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "field {field:?} does not belong to variant {variant:?}"
                            ))
                        })?;
                    let layout = self.mapper.enum_layout(adt, args)?;
                    let offset = layout
                        .variants
                        .get(variant.index() as usize)
                        .and_then(|variant| variant.fields.get(index))
                        .map(|field| field.offset)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "enum {adt:?} has no layout for variant {variant:?} field {index}"
                            ))
                        })?;
                    data = self.offset_ptr(data, offset)?;
                    ty = erased_field_type(self.tcx, variant_def.fields[index].ty, args);
                }
                Projection::Index { local, constant } => {
                    let element = match self.tcx.kind(ty) {
                        TyKind::Array { element, .. } | TyKind::Slice { element } => element,
                        _ => {
                            return Err(CodegenError::internal(format!(
                                "cannot index `{ty:?}` during code generation"
                            )));
                        }
                    };
                    let index = match constant {
                        Some(index) => self.mapper.usize_type()?.const_int(*index, false),
                        None => self
                            .load_operand(&seal_mir::Operand::Copy(Place::local(*local)))?
                            .into_int_value(),
                    };
                    data = self.index_ptr(data, index, element)?;
                    // The selected element is sized; a later field projection
                    // starts from a thin place even when the indexed sequence
                    // was a slice with a length word.
                    metadata = None;
                    ty = element;
                }
            }
        }
        Ok(PlaceParts { data, metadata, ty })
    }

    /// Computes the data address of `place`.
    ///
    /// This is the thin view used by sized value access. An unsized place still
    /// has a data address, but its metadata is only available through
    /// [`Self::place_parts`].
    pub(crate) fn place_ptr(&self, place: &Place) -> Result<PointerValue<'ctx>, CodegenError> {
        Ok(self.place_parts(place)?.data)
    }

    /// Splits a loaded pointer value into its data and metadata words.
    pub(crate) fn pointer_parts(
        &self,
        pointer: BasicValueEnum<'ctx>,
        pointee: TyId,
    ) -> Result<(PointerValue<'ctx>, Option<BasicValueEnum<'ctx>>), CodegenError> {
        match self.tcx.pointer_metadata(pointee) {
            PointerMetadata::Thin => match pointer {
                BasicValueEnum::PointerValue(pointer) => Ok((pointer, None)),
                other => Err(CodegenError::internal(format!(
                    "a thin pointer to `{pointee:?}` is not an LLVM pointer: {other:?}"
                ))),
            },
            PointerMetadata::Length | PointerMetadata::Vtable => {
                let BasicValueEnum::StructValue(fat) = pointer else {
                    return Err(CodegenError::internal(format!(
                        "a fat pointer to `{pointee:?}` is not an LLVM struct: {pointer:?}"
                    )));
                };
                let data = self
                    .build(
                        self.builder.build_extract_value(fat, 0, "pointer data"),
                        "pointer data",
                    )?
                    .into_pointer_value();
                let metadata = self.build(
                    self.builder.build_extract_value(fat, 1, "pointer metadata"),
                    "pointer metadata",
                )?;
                Ok((data, Some(metadata)))
            }
            PointerMetadata::Dependent(_) => Err(CodegenError::internal(format!(
                "a pointer to the dependent pointee `{pointee:?}` reached code generation"
            ))),
            PointerMetadata::Unknown => Err(CodegenError::internal(format!(
                "a pointer to the unresolved pointee `{pointee:?}` reached code generation"
            ))),
        }
    }

    /// Builds a fat pointer from its data and metadata words.
    ///
    /// The target type determines the LLVM struct, so this helper works for
    /// both `{ data, length }` and `{ data, vtable }` references.
    pub(crate) fn build_fat_pointer(
        &self,
        ty: TyId,
        data: PointerValue<'ctx>,
        metadata: BasicValueEnum<'ctx>,
        data_name: &str,
        metadata_name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        build_fat_pointer_value(
            self.builder,
            self.mapper,
            ty,
            data,
            metadata,
            data_name,
            metadata_name,
        )
    }

    /// Returns the address `offset` bytes past `pointer`.
    ///
    /// Enum field offsets come from the language layout, so the GEP stays inside
    /// the enum allocation and may carry the inbounds guarantee.
    fn offset_ptr(
        &self,
        pointer: PointerValue<'ctx>,
        offset: u64,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let offset = self.mapper.usize_type()?.const_int(offset, false);
        self.build(
            gep(
                self.builder,
                pointer,
                self.context.i8_type(),
                &[offset],
                true,
            ),
            "field pointer",
        )
    }

    /// Returns the address of `index` elements into an array.
    ///
    /// Bounds checking happens in MIR before this point, so the GEP is inbounds.
    /// LLVM computes the stride from the element type and preserves provenance;
    /// no integer round trip is involved.
    pub(crate) fn index_ptr(
        &self,
        pointer: PointerValue<'ctx>,
        index: inkwell::values::IntValue<'ctx>,
        element: TyId,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let element_type = self.mapper.basic(element)?;
        self.build(
            gep(self.builder, pointer, element_type, &[index], true),
            "array element address",
        )
    }

    /// Returns the type of the value stored at `place`.
    pub(crate) fn place_type(&self, place: &Place) -> Result<TyId, CodegenError> {
        let mut ty = match place.root {
            seal_mir::PlaceRoot::Local(local) => self.local_type(local),
            // A static's storage is the authoritative source of its type, so a
            // missing global is an invariant violation. A const root still
            // resolves through HIR even though MIR should have materialized it.
            seal_mir::PlaceRoot::Static(def) => {
                if let Some((_, ty)) = self.externals.static_global(def) {
                    ty
                } else {
                    self.globals.static_type(def).ok_or_else(|| {
                        CodegenError::internal(format!(
                            "static {def:?} has no declared global during code generation"
                        ))
                    })?
                }
            }
            seal_mir::PlaceRoot::Const(def) => self
                .hir
                .body_ret(def)
                .unwrap_or_else(|| self.tcx.error_ty()),
        };
        for projection in &place.projections {
            match projection {
                Projection::Deref | Projection::RawDeref => {
                    ty = match self.tcx.kind(ty) {
                        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => pointee,
                        other => {
                            return Err(CodegenError::internal(format!(
                                "cannot dereference `{other:?}` during code generation"
                            )));
                        }
                    };
                }
                Projection::Field(field) => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a field from `{ty:?}` during code generation"
                        )));
                    };
                    let definition = self.tcx.adt(adt);
                    let index = definition
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "field {field:?} does not belong to aggregate {adt:?}"
                            ))
                        })?;
                    ty = erased_field_type(self.tcx, definition.fields[index].ty, args);
                }
                Projection::UnionField(field) => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a union field from `{ty:?}` during code generation"
                        )));
                    };
                    let definition = self.tcx.adt(adt);
                    if !definition.is_union() {
                        return Err(CodegenError::internal(format!(
                            "union field {field:?} was projected from the non-union {adt:?}"
                        )));
                    }
                    let index = definition
                        .fields
                        .iter()
                        .position(|candidate| candidate.def == *field)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "field {field:?} does not belong to union {adt:?}"
                            ))
                        })?;
                    ty = erased_field_type(self.tcx, definition.fields[index].ty, args);
                }
                Projection::TupleField(index) => {
                    let TyKind::Tuple(tuple) = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project a tuple element from `{ty:?}` during code generation"
                        )));
                    };
                    ty = self
                        .tcx
                        .tuple_element(tuple, *index as usize)
                        .ok_or_else(|| {
                            CodegenError::internal(format!(
                                "tuple element {index} is outside {ty:?}"
                            ))
                        })?;
                }
                Projection::VariantField { variant, field } => {
                    let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
                        return Err(CodegenError::internal(format!(
                            "cannot project an enum field from `{ty:?}` during code generation"
                        )));
                    };
                    let definition = self.tcx.adt(adt);
                    let variant_def = definition.variant(*variant).ok_or_else(|| {
                        CodegenError::internal(format!(
                            "variant {variant:?} does not belong to enum {adt:?}"
                        ))
                    })?;
                    let field = variant_def.field(*field).ok_or_else(|| {
                        CodegenError::internal(format!(
                            "field {field:?} does not belong to variant {variant:?}"
                        ))
                    })?;
                    ty = erased_field_type(self.tcx, field.ty, args);
                }
                Projection::Index { .. } => {
                    ty = match self.tcx.kind(ty) {
                        TyKind::Array { element, .. } | TyKind::Slice { element } => element,
                        _ => {
                            return Err(CodegenError::internal(format!(
                                "cannot index `{ty:?}` during code generation"
                            )));
                        }
                    };
                }
            }
        }
        Ok(ty)
    }
}
