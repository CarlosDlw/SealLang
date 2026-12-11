//! Metadata-dependent size, alignment, and tail offsets.
//!
//! A custom dynamically sized struct has a static prefix and a tail whose
//! layout depends on the pointer's metadata word. Every consumer that needs a
//! tail address, a value size, or a value alignment goes through this module,
//! so the formula exists once. Drop glue builds the same [`RuntimeLayout`] as
//! field projection and `size_of_val`/`align_of_val`.

use inkwell::IntPredicate;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use seal_layout::{DstLayout, VtableLayout, VtableSlot};
use seal_llvm_ffi::gep;
use seal_ty::{TyCtxt, TyId, TyKind};

use crate::error::CodegenError;
use crate::function::FunctionLowerer;
use crate::types::TypeMapper;

/// Shared builder for metadata-dependent layout operations.
pub(crate) struct RuntimeLayout<'a, 'ctx> {
    context: &'ctx Context,
    builder: &'a Builder<'ctx>,
    mapper: &'a TypeMapper<'ctx>,
    tcx: &'a TyCtxt,
}

impl<'a, 'ctx> RuntimeLayout<'a, 'ctx> {
    /// Creates the helper for one function or glue body.
    pub(crate) fn new(
        context: &'ctx Context,
        builder: &'a Builder<'ctx>,
        mapper: &'a TypeMapper<'ctx>,
        tcx: &'a TyCtxt,
    ) -> Self {
        Self {
            context,
            builder,
            mapper,
            tcx,
        }
    }

    /// Returns the runtime size and alignment of `ty` for `metadata`.
    ///
    /// `metadata` is the length or vtable word paired with the value's data
    /// address. A sized type has a static layout and ignores the word.
    pub(crate) fn value_layout(
        &self,
        ty: TyId,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
        let usize_ty = self.mapper.usize_type()?;
        match self.tcx.kind(ty) {
            TyKind::Str => {
                let length = metadata.into_int_value();
                Ok((length, usize_ty.const_int(1, false)))
            }
            TyKind::Slice { element } => {
                let length = metadata.into_int_value();
                let element_layout = self.mapper.layout(element)?;
                let align = usize_ty.const_int(element_layout.align(), false);
                let element_size = usize_ty.const_int(element_layout.size(), false);
                let size = self.build(
                    self.builder
                        .build_int_mul(length, element_size, "slice size"),
                    "slice size",
                )?;
                Ok((size, align))
            }
            TyKind::Dyn { .. } => {
                let layout = VtableLayout::for_object(self.tcx, ty).map_err(|error| {
                    CodegenError::internal(format!(
                        "the dynamic layout's trait object has an invalid vtable: {error}"
                    ))
                })?;
                let vtable_type = self.mapper.vtable_type(layout.entries().len())?;
                let table = metadata.into_pointer_value();
                let size = self.load_vtable_word(vtable_type, table, VtableSlot::SIZE)?;
                let align = self.load_vtable_word(vtable_type, table, VtableSlot::ALIGN)?;
                Ok((size, align))
            }
            TyKind::Adt { adt, args, .. } => {
                if self.tcx.is_custom_dst(ty) {
                    let dst = self.mapper.dst_layout(adt, args)?;
                    return self.custom_dst_layout(&dst, metadata);
                }
                let layout = self.mapper.layout(ty)?;
                Ok((
                    usize_ty.const_int(layout.size(), false),
                    usize_ty.const_int(layout.align(), false),
                ))
            }
            _ => {
                let layout = self.mapper.layout(ty)?;
                Ok((
                    usize_ty.const_int(layout.size(), false),
                    usize_ty.const_int(layout.align(), false),
                ))
            }
        }
    }

    /// Returns the address of a custom DST's trailing field.
    pub(crate) fn tail_offset(
        &self,
        data: PointerValue<'ctx>,
        dst: &DstLayout,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let (_, tail_align) = self.value_layout(dst.tail, metadata)?;
        let prefix_size = self
            .mapper
            .usize_type()?
            .const_int(dst.prefix_layout.size(), false);
        let offset = self.round_up(prefix_size, tail_align)?;
        self.build(
            gep(self.builder, data, self.context.i8_type(), &[offset], true),
            "tail field pointer",
        )
    }

    fn custom_dst_layout(
        &self,
        dst: &DstLayout,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
        let usize_ty = self.mapper.usize_type()?;
        let (tail_size, tail_align) = self.value_layout(dst.tail, metadata)?;
        let prefix_size = usize_ty.const_int(dst.prefix_layout.size(), false);
        let tail_offset = self.round_up(prefix_size, tail_align)?;
        let align = self
            .build(
                self.builder.build_select(
                    self.build(
                        self.builder.build_int_compare(
                            IntPredicate::UGT,
                            tail_align,
                            usize_ty.const_int(dst.prefix_layout.align(), false),
                            "tail alignment larger",
                        ),
                        "tail alignment larger",
                    )?,
                    tail_align,
                    usize_ty.const_int(dst.prefix_layout.align(), false),
                    "dst alignment",
                ),
                "dst alignment",
            )?
            .into_int_value();
        let end = self.build(
            self.builder
                .build_int_add(tail_offset, tail_size, "dst end"),
            "dst end",
        )?;
        let size = self.round_up(end, align)?;
        Ok((size, align))
    }

    fn load_vtable_word(
        &self,
        vtable_type: inkwell::types::StructType<'ctx>,
        table: PointerValue<'ctx>,
        slot: VtableSlot,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        let slot_pointer = self.build(
            self.builder
                .build_struct_gep(vtable_type, table, slot.index(), "layout slot"),
            "layout slot",
        )?;
        Ok(self
            .build(
                self.builder
                    .build_load(self.mapper.usize_type()?, slot_pointer, "layout word"),
                "layout word",
            )?
            .into_int_value())
    }

    fn round_up(
        &self,
        value: IntValue<'ctx>,
        align: IntValue<'ctx>,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        let usize_ty = self.mapper.usize_type()?;
        let one = usize_ty.const_int(1, false);
        let zero = usize_ty.const_int(0, false);
        let mask = self.build(
            self.builder.build_int_sub(align, one, "alignment mask"),
            "alignment mask",
        )?;
        let biased = self.build(
            self.builder.build_int_add(value, mask, "rounded bias"),
            "rounded bias",
        )?;
        let negative_align = self.build(
            self.builder
                .build_int_sub(zero, align, "negative alignment"),
            "negative alignment",
        )?;
        self.build(
            self.builder
                .build_and(biased, negative_align, "rounded offset"),
            "rounded offset",
        )
    }

    fn build<T>(
        &self,
        result: Result<T, BuilderError>,
        operation: &str,
    ) -> Result<T, CodegenError> {
        result
            .map_err(|error| CodegenError::internal(format!("cannot build {operation}: {error:?}")))
    }
}

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Returns the runtime size and alignment of `ty` for `metadata`.
    pub(crate) fn dynamic_value_layout(
        &self,
        ty: TyId,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
        RuntimeLayout::new(self.context, self.builder, self.mapper, self.tcx)
            .value_layout(ty, metadata)
    }

    /// Returns the address of a custom DST's trailing field.
    pub(crate) fn dynamic_tail_offset(
        &self,
        data: PointerValue<'ctx>,
        dst: &DstLayout,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        RuntimeLayout::new(self.context, self.builder, self.mapper, self.tcx)
            .tail_offset(data, dst, metadata)
    }
}
