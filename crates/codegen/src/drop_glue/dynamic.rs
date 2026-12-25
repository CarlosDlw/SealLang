//! Dynamic drop glue bodies.
//!
//! A trait object drops through the first vtable slot, which names the concrete
//! type's sized glue. A custom DST calls its destructor with a fat receiver,
//! drops its sized prefix fields at their static offsets, and then drops its
//! tail at the metadata-dependent offset. The root metadata word is preserved
//! unchanged for the tail's own glue.

use inkwell::AddressSpace;
use inkwell::values::{BasicValueEnum, PointerValue};
use seal_layout::{VtableLayout, VtableSlot};
use seal_ty::{TyId, TyKind};

use super::GlueBuilder;
use crate::dynamic_layout::RuntimeLayout;
use crate::error::CodegenError;
use crate::types::erased_field_type;

impl<'ctx> GlueBuilder<'_, 'ctx> {
    /// Emits a call through a trait object's vtable drop slot.
    pub(super) fn emit_dyn_object(
        &self,
        ty: TyId,
        data: PointerValue<'ctx>,
        table: PointerValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let tcx = self.hir.ty_ctxt();
        if !matches!(tcx.kind(ty), TyKind::Dyn { .. }) {
            return Err(CodegenError::internal(format!(
                "a trait-object drop glue names `{ty:?}`"
            )));
        }
        let layout = VtableLayout::for_object(tcx, ty).map_err(|error| {
            CodegenError::internal(format!(
                "the drop glue's trait object has an invalid vtable: {error}"
            ))
        })?;
        let vtable_type = self.mapper.vtable_type(layout.entries().len())?;
        let slot = self.build(
            self.builder.build_struct_gep(
                vtable_type,
                table,
                VtableSlot::DROP.index(),
                "drop.vtable",
            ),
            "vtable drop slot",
        )?;
        let callee = self
            .build(
                self.builder
                    .build_load(self.mapper.pointer(), slot, "drop.callee"),
                "vtable drop load",
            )?
            .into_pointer_value();
        let pointer = self.context.ptr_type(AddressSpace::default());
        let signature = self.context.void_type().fn_type(&[pointer.into()], false);
        self.build(
            self.builder
                .build_indirect_call(signature, callee, &[data.into()], "drop"),
            "vtable drop call",
        )?;
        Ok(())
    }

    /// Emits the prefix and tail drops of a custom DST glue.
    pub(super) fn emit_dst_fields(
        &self,
        ty: TyId,
        fields: &[TyId],
        tail: Option<TyId>,
        data: PointerValue<'ctx>,
        metadata: BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        let tcx = self.hir.ty_ctxt();
        let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
            return Err(CodegenError::internal(format!(
                "a custom DST drop glue names `{ty:?}`"
            )));
        };
        let definition = tcx.adt(adt);
        let dst = self.mapper.dst_layout(adt, args)?;
        if dst.tail_field > definition.fields.len() || dst.prefix_fields.len() != dst.tail_field {
            return Err(CodegenError::internal(format!(
                "the layout of `{ty:?}` disagrees with its field count"
            )));
        }
        let mut remaining = fields.iter().copied();
        for (index, field) in definition.fields[..dst.tail_field].iter().enumerate() {
            let field_ty = erased_field_type(tcx, field.ty, args);
            if !tcx.needs_drop(field_ty) {
                continue;
            }
            let child = remaining.next().ok_or_else(|| {
                CodegenError::internal(format!(
                    "the drop glue of `{ty:?}` lists fewer prefix fields than it drops"
                ))
            })?;
            if child != field_ty {
                return Err(CodegenError::internal(format!(
                    "the drop glue of `{ty:?}` names `{child:?}` where prefix field {index} is `{field_ty:?}`"
                )));
            }
            let pointer = self.offset(data, dst.prefix_fields[index].offset)?;
            self.call_child(child, pointer, None)?;
        }
        if remaining.next().is_some() {
            return Err(CodegenError::internal(format!(
                "the drop glue of `{ty:?}` lists more prefix fields than it drops"
            )));
        }
        if let Some(tail) = tail {
            let pointer = RuntimeLayout::new(self.context, self.builder, self.mapper, tcx)
                .tail_offset(data, &dst, metadata)?;
            self.call_child(tail, pointer, Some(metadata))?;
        }
        Ok(())
    }
}
