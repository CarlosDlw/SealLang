//! Reading operands.

use inkwell::values::BasicValueEnum;
use seal_mir::{Constant, Operand};
use seal_ty::TyId;

use crate::error::CodegenError;
use crate::function::FunctionLowerer;

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Returns the type of the value read by `operand`.
    pub(crate) fn operand_type(&self, operand: &Operand) -> Result<TyId, CodegenError> {
        Ok(match operand {
            Operand::Copy(place) | Operand::Move(place) => self.place_type(place)?,
            Operand::Const(reference) => self.hir.const_ref_ty(*reference).ok_or_else(|| {
                CodegenError::internal(format!(
                    "constant operand {reference:?} has no declared type"
                ))
            })?,
            Operand::Constant(constant) => match constant {
                Constant::Int { ty, .. }
                | Constant::Float { ty, .. }
                | Constant::Str { ty, .. }
                | Constant::CStr { ty, .. } => *ty,
                Constant::Bool(_) => self.tcx.bool_ty(),
                Constant::Char(_) => self.tcx.char_ty(),
                Constant::FunctionAddr { ty, .. } | Constant::ClosureFnPtr { ty, .. } => *ty,
                Constant::ConstParam { ty, .. } => *ty,
                Constant::ConstArg(seal_ty::ConstArg::Value { ty, .. }) => *ty,
                Constant::ConstArg(_) => {
                    return Err(CodegenError::internal(
                        "an unevaluated const argument reached code generation",
                    ));
                }
                Constant::Unit => self.tcx.unit_ty(),
            },
        })
    }

    /// Loads the value read by `operand`.
    pub(crate) fn load_operand(
        &self,
        operand: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match operand {
            Operand::Constant(
                Constant::FunctionAddr { instance, ty } | Constant::ClosureFnPtr { instance, ty },
            ) => self.function_address(*instance, *ty),
            Operand::Constant(constant) => self.constants.emit(constant),
            // A value constant is read from one private global holding its
            // evaluated memory image, so aggregate constants with relocations
            // reach the body as ordinary loads of the language type.
            Operand::Const(reference) => {
                // A read names the instantiation whose initializer produced its
                // value: the definition itself for a module constant, the
                // selected implementation for an associated one. A projection
                // that still names a declaration has no value to load.
                let instance = self.hir.const_instance(*reference).ok_or_else(|| {
                    CodegenError::internal(format!(
                        "constant operand {reference:?} has no selected implementation"
                    ))
                })?;
                let global = self
                    .values
                    .value_global(self.module, instance, self.pointers)?;
                let ty = self.mapper.basic(self.operand_type(operand)?)?;
                self.build(
                    self.builder
                        .build_load(ty, global.as_pointer_value(), "constant value"),
                    "constant load",
                )
            }
            Operand::Copy(place) | Operand::Move(place) => {
                let pointer = self.place_ptr(place)?;
                let ty = self.mapper.basic(self.place_type(place)?)?;
                self.build(self.builder.build_load(ty, pointer, "load"), "operand load")
            }
        }
    }
}
