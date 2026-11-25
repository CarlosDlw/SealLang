//! Emitting compile-time type properties.
//!
//! A `type_name` query interned a string is not needed: the concrete type name
//! becomes a private string global, exactly like a string literal. Layout
//! queries read the target's `LayoutCtxt`, so `size_of` and `align_of` agree
//! with every other layout decision the backend makes.

use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;
use seal_layout::{VtableLayout, VtableSlot};
use seal_mir::{Operand, TypeInfoKind};
use seal_ty::{TyId, TyKind};

use crate::error::CodegenError;
use crate::function::FunctionLowerer;

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Produces the value of a type-information query.
    pub(crate) fn type_info(
        &self,
        query: TypeInfoKind,
        ty: TyId,
        path: &[usize],
        arg: Option<&Operand>,
        result_ty: TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match query {
            TypeInfoKind::Name => {
                let name = self.tcx.display_with(ty, self.interner).to_string();
                let (data, length) = self.constants.string_global(&name)?;
                let BasicTypeEnum::StructType(fat) = self.mapper.basic(result_ty)? else {
                    return Err(CodegenError::internal(
                        "a type name does not have a `*str` result type",
                    ));
                };
                Ok(fat.const_named_struct(&[data.into(), length.into()]).into())
            }
            TypeInfoKind::Size | TypeInfoKind::Align => {
                let layout = self.mapper.layout(ty)?;
                let value = if matches!(query, TypeInfoKind::Size) {
                    layout.size()
                } else {
                    layout.align()
                };
                Ok(self.mapper.usize_type()?.const_int(value, false).into())
            }
            TypeInfoKind::Offset => {
                let offset = self.mapper.offset_of(ty, path)?;
                Ok(self.mapper.usize_type()?.const_int(offset, false).into())
            }
            TypeInfoKind::NeedsDrop => {
                let needs_drop = self.tcx.needs_drop(ty);
                Ok(self
                    .context
                    .bool_type()
                    .const_int(u64::from(needs_drop), false)
                    .into())
            }
            TypeInfoKind::SizeOfVal | TypeInfoKind::AlignOfVal => {
                let arg = arg.ok_or_else(|| {
                    CodegenError::internal("a value layout query has no pointer argument")
                })?;
                if self.tcx.is_sized(ty) {
                    let layout = self.mapper.layout(ty)?;
                    let value = if matches!(query, TypeInfoKind::SizeOfVal) {
                        layout.size()
                    } else {
                        layout.align()
                    };
                    return Ok(self.mapper.usize_type()?.const_int(value, false).into());
                }
                self.unsized_value_layout(query, ty, arg)
            }
        }
    }

    /// Reads size or alignment from a fat pointer's metadata.
    fn unsized_value_layout(
        &self,
        query: TypeInfoKind,
        ty: TyId,
        arg: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let pointer = self.load_operand(arg)?;
        match self.tcx.kind(ty) {
            TyKind::Str => {
                let fat = pointer.into_struct_value();
                let length = self
                    .build(
                        self.builder.build_extract_value(fat, 1, "string length"),
                        "string length",
                    )?
                    .into_int_value();
                if matches!(query, TypeInfoKind::SizeOfVal) {
                    Ok(length.into())
                } else {
                    Ok(self.mapper.usize_type()?.const_int(1, false).into())
                }
            }
            TyKind::Slice { element } => {
                let fat = pointer.into_struct_value();
                let length = self
                    .build(
                        self.builder.build_extract_value(fat, 1, "slice length"),
                        "slice length",
                    )?
                    .into_int_value();
                let element_layout = self.mapper.layout(element)?;
                if !matches!(query, TypeInfoKind::SizeOfVal) {
                    return Ok(self
                        .mapper
                        .usize_type()?
                        .const_int(element_layout.align(), false)
                        .into());
                }
                let element_size = self
                    .mapper
                    .usize_type()?
                    .const_int(element_layout.size(), false);
                let size = self.build(
                    self.builder
                        .build_int_mul(length, element_size, "slice size"),
                    "slice size",
                )?;
                Ok(size.into())
            }
            TyKind::Dyn { .. } => {
                let layout = VtableLayout::for_object(self.tcx, ty).map_err(|error| {
                    CodegenError::internal(format!(
                        "the value layout's trait object has an invalid vtable: {error}"
                    ))
                })?;
                let vtable_type = self.mapper.vtable_type(layout.entries().len())?;
                let fat = pointer.into_struct_value();
                let table = self
                    .build(
                        self.builder
                            .build_extract_value(fat, 1, "value layout vtable"),
                        "value layout vtable",
                    )?
                    .into_pointer_value();
                let slot = if matches!(query, TypeInfoKind::SizeOfVal) {
                    VtableSlot::SIZE
                } else {
                    VtableSlot::ALIGN
                };
                let slot_pointer = self.build(
                    self.builder.build_struct_gep(
                        vtable_type,
                        table,
                        slot.index(),
                        "value layout slot",
                    ),
                    "value layout slot",
                )?;
                Ok(self
                    .build(
                        self.builder.build_load(
                            self.mapper.usize_type()?,
                            slot_pointer,
                            "value layout",
                        ),
                        "value layout load",
                    )?
                    .into_int_value()
                    .into())
            }
            TyKind::Adt { .. } if self.tcx.is_custom_dst(ty) => {
                let fat = pointer.into_struct_value();
                let metadata = self.build(
                    self.builder
                        .build_extract_value(fat, 1, "custom DST metadata"),
                    "custom DST metadata",
                )?;
                let (size, align) = self.dynamic_value_layout(ty, metadata)?;
                Ok(if matches!(query, TypeInfoKind::SizeOfVal) {
                    size.into()
                } else {
                    align.into()
                })
            }
            other => Err(CodegenError::internal(format!(
                "a value layout query reached the unsupported pointee `{other:?}`"
            ))),
        }
    }
}
