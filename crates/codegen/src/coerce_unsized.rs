//! Rebuilding an owning wrapper during an unsizing conversion.
//!
//! The source and target are the same struct with one changed pointer field.
//! Code generation loads the source aggregate, converts only that field, copies
//! every sibling unchanged, and inserts the values into the target's LLVM
//! struct. Rebuilding field by field keeps the operation structural: no size,
//! alignment, or bit pattern from the source representation is reused.

use inkwell::values::{AggregateValueEnum, BasicValueEnum};
use seal_mir::Operand;
use seal_ty::{TyId, TyKind};

use crate::error::CodegenError;
use crate::function::FunctionLowerer;
use crate::types::erased_field_type;

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Rebuilds a sized owning wrapper with its pointer field unsized.
    pub(crate) fn make_coerce_unsized(
        &self,
        source: &Operand,
        source_ty: TyId,
        target_ty: TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let value = self.load_operand(source)?;
        self.rebuild_wrapper(value, source_ty, target_ty)
    }

    /// Rebuilds one structural wrapper level and recurses into a nested one.
    fn rebuild_wrapper(
        &self,
        value: BasicValueEnum<'ctx>,
        source_ty: TyId,
        target_ty: TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if source_ty == target_ty {
            return Ok(value);
        }
        let (
            TyKind::Adt {
                adt: source_adt,
                args: source_args,
                ..
            },
            TyKind::Adt {
                adt: target_adt,
                args: target_args,
                ..
            },
        ) = (self.tcx.kind(source_ty), self.tcx.kind(target_ty))
        else {
            return Err(CodegenError::internal(format!(
                "an owning unsizing conversion names non-struct types `{source_ty:?}` and `{target_ty:?}`"
            )));
        };
        if source_adt != target_adt {
            return Err(CodegenError::internal(format!(
                "an owning unsizing conversion changes its struct from `{source_ty:?}` to `{target_ty:?}`"
            )));
        }
        let definition = self.tcx.adt(source_adt);
        let mut changed = None;
        for (index, field) in definition.fields.iter().enumerate() {
            let source_field = erased_field_type(self.tcx, field.ty, source_args);
            let target_field = erased_field_type(self.tcx, field.ty, target_args);
            if source_field == target_field {
                continue;
            }
            if changed
                .replace((index, source_field, target_field))
                .is_some()
            {
                return Err(CodegenError::internal(format!(
                    "an owning unsizing conversion changes more than one field of `{source_ty:?}`"
                )));
            }
        }
        let (changed_index, source_field_ty, target_field_ty) = changed.ok_or_else(|| {
            CodegenError::internal(format!(
                "an owning unsizing conversion from `{source_ty:?}` to `{target_ty:?}` has no changed field"
            ))
        })?;

        let BasicValueEnum::StructValue(source_value) = value else {
            return Err(CodegenError::internal(format!(
                "the source wrapper `{source_ty:?}` is not an LLVM struct value: {value:?}"
            )));
        };
        let target_type = self.mapper.adt(target_adt, target_args)?;
        let mut aggregate = target_type.get_undef();
        for index in 0..definition.fields.len() {
            let extracted = self.build(
                self.builder
                    .build_extract_value(source_value, index as u32, "wrapper field"),
                "wrapper field extraction",
            )?;
            let field_value = if index == changed_index {
                match (
                    self.tcx.kind(source_field_ty),
                    self.tcx.kind(target_field_ty),
                ) {
                    (
                        TyKind::Ref { .. } | TyKind::RawPtr { .. },
                        TyKind::Ref { .. } | TyKind::RawPtr { .. },
                    ) => self.coerce_pointer_value(extracted, source_field_ty, target_field_ty)?,
                    _ => self.rebuild_wrapper(extracted, source_field_ty, target_field_ty)?,
                }
            } else {
                extracted
            };
            let inserted = self.build(
                self.builder.build_insert_value(
                    aggregate,
                    field_value,
                    index as u32,
                    "wrapper field",
                ),
                "wrapper field insertion",
            )?;
            aggregate = match inserted {
                AggregateValueEnum::StructValue(value) => value,
                other => {
                    return Err(CodegenError::internal(format!(
                        "owning wrapper reconstruction produced {other:?}"
                    )));
                }
            };
        }
        Ok(aggregate.into())
    }
}
