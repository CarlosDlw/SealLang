//! Compile-time type properties read at run time.
//!
//! `size_of::<T>()`, `align_of::<T>()`, `offset_of!`, `type_name::<T>()`, and the
//! value queries behind them are part of the language, not of the catalog of
//! intrinsic methods. Each one is answered from the same [`seal_layout`] context
//! code generation uses, so a size, an alignment, or a field offset written by a
//! macro is the byte position the backend would use.
//!
//! The value queries (`size_of_val`, `align_of_val`) keep their metadata: a
//! slice reports its length times its element size, a string reports its byte
//! length, and a trait object reports the erased concrete type's layout.

use seal_interp::ConstValue;
use seal_mir::TypeInfoKind;
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use crate::error::VmError;
use crate::interp::Machine;

impl Machine<'_> {
    /// Answers one `TypeInfo` query for `ty`.
    ///
    /// `arg` is the evaluated pointer for the value queries. `result_ty` is the
    /// type the query produces, so the caller never has to reconstruct `usize`
    /// or `*str`.
    pub(crate) fn type_info(
        &mut self,
        query: TypeInfoKind,
        ty: TyId,
        path: &[usize],
        arg: Option<ConstValue>,
        result_ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        match query {
            TypeInfoKind::Name => {
                let interner = self.env.interner();
                let mut name = String::new();
                self.env
                    .with_types(&mut |tcx| name = tcx.display_with(ty, interner).to_string());
                let value = self.env.interner().intern(&name);
                Ok(ConstValue::Str {
                    value,
                    ty: result_ty,
                })
            }
            TypeInfoKind::Size | TypeInfoKind::Align => {
                let layout = self
                    .layouts()
                    .layout_of(ty)
                    .map_err(|error| self.layout_fault(error, span))?;
                let bits = if matches!(query, TypeInfoKind::Size) {
                    layout.size()
                } else {
                    layout.align()
                };
                Ok(ConstValue::Int {
                    bits: u128::from(bits),
                    ty: result_ty,
                })
            }
            TypeInfoKind::Offset => {
                let offset = self
                    .layouts()
                    .offset_of(ty, path)
                    .map_err(|error| self.layout_fault(error, span))?;
                Ok(ConstValue::Int {
                    bits: u128::from(offset),
                    ty: result_ty,
                })
            }
            TypeInfoKind::SizeOfVal | TypeInfoKind::AlignOfVal => {
                let value = arg.ok_or_else(|| {
                    self.shape_fault("value layout query", "no pointer argument", span)
                })?;
                let (size, align) = self.value_layout(ty, &value, span)?;
                let bits = if matches!(query, TypeInfoKind::SizeOfVal) {
                    size
                } else {
                    align
                };
                Ok(ConstValue::Int {
                    bits: u128::from(bits),
                    ty: result_ty,
                })
            }
            TypeInfoKind::NeedsDrop => Ok(ConstValue::Bool(self.env.types().needs_drop(ty))),
        }
    }

    /// Returns the byte size and alignment of the value `value` names for `ty`.
    ///
    /// A sized pointee uses its layout. An unsized one reads the metadata the
    /// pointer carries, which is the only place that metadata exists.
    fn value_layout(
        &self,
        ty: TyId,
        value: &ConstValue,
        span: Span,
    ) -> Result<(u64, u64), VmError> {
        if self.env.types().is_sized(ty) {
            let layout = self
                .layouts()
                .layout_of(ty)
                .map_err(|error| self.layout_fault(error, span))?;
            return Ok((layout.size(), layout.align()));
        }
        match self.kind(ty) {
            TyKind::Str => {
                let length = match value {
                    ConstValue::Str { value, .. } | ConstValue::RawStr { value, .. } => {
                        self.env.interner().resolve(*value).len() as u64
                    }
                    ConstValue::RawStrData { value, .. } => {
                        self.env.interner().resolve(*value).len() as u64
                    }
                    other => {
                        return Err(self.shape_fault(
                            "string layout query",
                            crate::store::shape(other),
                            span,
                        ));
                    }
                };
                Ok((length, 1))
            }
            TyKind::Slice { element } => {
                let length = match value {
                    ConstValue::Slice { length, .. } | ConstValue::RawSlice { length, .. } => {
                        *length
                    }
                    other => {
                        return Err(self.shape_fault(
                            "slice layout query",
                            crate::store::shape(other),
                            span,
                        ));
                    }
                };
                let layout = self
                    .layouts()
                    .layout_of(element)
                    .map_err(|error| self.layout_fault(error, span))?;
                let size = layout.size().checked_mul(length).ok_or_else(|| {
                    self.shape_fault(
                        "slice layout query",
                        "a size beyond the address space",
                        span,
                    )
                })?;
                Ok((size, layout.align()))
            }
            TyKind::Dyn { .. } => {
                let concrete = match value {
                    ConstValue::Dyn { concrete, .. } | ConstValue::RawDyn { concrete, .. } => {
                        *concrete
                    }
                    other => {
                        return Err(self.shape_fault(
                            "trait-object layout query",
                            crate::store::shape(other),
                            span,
                        ));
                    }
                };
                let layout = self
                    .layouts()
                    .layout_of(concrete)
                    .map_err(|error| self.layout_fault(error, span))?;
                Ok((layout.size(), layout.align()))
            }
            other => Err(self.unsupported(
                format!("value layout query on an unsized `{other:?}` pointee"),
                span,
            )),
        }
    }
}
