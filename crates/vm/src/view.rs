//! Fat pointers built from places: slice references, string views, and views.
//!
//! A slice reference and a string view are both a data address and a length, so
//! building one is a matter of naming the bytes: an array contributes its own
//! address and length, and a slice contributes the tail its pointer already
//! names. The range is checked here even though lowering already checked it,
//! because a range is a program value and a value can be wrong.
//!
//! An owned view and a raw view go the other way: they rebuild a checked
//! reference around a raw pointer's bits. The pointer keeps its provenance, so
//! the reference names the same storage and the ordinary accesses check it.

use seal_interp::ConstValue;
use seal_mir::{Operand, Place, StrViewKind};
use seal_span::Span;
use seal_ty::{RefKind, TyId, TyKind};

use crate::error::VmError;
use crate::interp::Machine;
use crate::intrinsic::Text;

impl Machine<'_> {
    /// Reads the length a fat pointer carries as metadata.
    pub(crate) fn len(&mut self, slice: &Operand, span: Span) -> Result<ConstValue, VmError> {
        let value = self.read_operand(slice, span)?;
        let length = match &value {
            ConstValue::Slice { length, .. } | ConstValue::RawSlice { length, .. } => *length,
            ConstValue::Str { value, .. } | ConstValue::RawStr { value, .. } => {
                self.env.interner().resolve(*value).len() as u64
            }
            ConstValue::RawStrData { value, offset, .. } => {
                (self.env.interner().resolve(*value).len() as u64).saturating_sub(*offset)
            }
            other => {
                return Err(self.shape_fault("slice length", crate::store::shape(other), span));
            }
        };
        Ok(ConstValue::Int {
            bits: u128::from(length),
            ty: self.env.types().uint_ty(seal_ty::UintTy::Usize),
        })
    }

    /// Builds a slice reference for the range `start..end` of `base`.
    pub(crate) fn slice_ref(
        &mut self,
        base: &Place,
        start: Option<&Operand>,
        end: Option<&Operand>,
        kind: RefKind,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let _ = kind;
        let resolved = self.resolve_place(base, span)?;
        let (target, base_offset, length, element) = match self.kind(resolved.ty()) {
            TyKind::Array { element, length } => {
                let Some(length) = self.env.types().const_to_u64(length) else {
                    return Err(self.unsupported("array length is not concrete", span));
                };
                let (target, offset) = resolved.address().ok_or_else(|| {
                    self.unsupported(
                        "slice of a projection inside a frame slot (it has no byte address)",
                        span,
                    )
                })?;
                (target, offset, length, element)
            }
            TyKind::Ref { pointee, .. } if matches!(self.kind(pointee), TyKind::Slice { .. }) => {
                let value = self.read_resolved(&resolved, span)?;
                match value {
                    ConstValue::Slice {
                        target,
                        offset,
                        length,
                        element,
                    }
                    | ConstValue::RawSlice {
                        target,
                        offset,
                        length,
                        element,
                        ..
                    } => (target, offset, length, element),
                    other => {
                        return Err(self.shape_fault(
                            "slice reference",
                            crate::store::shape(&other),
                            span,
                        ));
                    }
                }
            }
            TyKind::Slice { element } => {
                let value = self.read_resolved(&resolved, span)?;
                match value {
                    ConstValue::Slice {
                        target,
                        offset,
                        length,
                        ..
                    }
                    | ConstValue::RawSlice {
                        target,
                        offset,
                        length,
                        ..
                    } => (target, offset, length, element),
                    other => {
                        return Err(self.shape_fault(
                            "slice reference",
                            crate::store::shape(&other),
                            span,
                        ));
                    }
                }
            }
            other => {
                return Err(
                    self.unsupported(format!("slice reference of a `{other:?}` place"), span)
                );
            }
        };
        let start = match start {
            Some(operand) => self.int_argument(operand, span)?,
            None => 0,
        };
        let end = match end {
            Some(operand) => self.int_argument(operand, span)?,
            None => u128::from(length),
        };
        if start > end || end > u128::from(length) {
            return Err(self.panic(
                "a slice range must lie inside the sequence".to_owned(),
                None,
                span,
            ));
        }
        let (start, end) = (start as u64, end as u64);
        let stride = self.size_of_ty(element, span)?;
        let offset = base_offset + start * stride;
        Ok(ConstValue::Slice {
            target,
            offset,
            length: end - start,
            element,
        })
    }

    /// Builds a string or byte view over `base`.
    pub(crate) fn str_view(
        &mut self,
        kind: StrViewKind,
        base: &Place,
        start: Option<&Operand>,
        end: Option<&Operand>,
        _ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let resolved = self.resolve_place(base, span)?;
        let value = self.read_resolved(&resolved, span)?;
        let text = self.text_of(&value, span)?;
        match kind {
            StrViewKind::Substring => {
                let length = text.len();
                let start = match start {
                    Some(operand) => {
                        u64::try_from(self.int_argument(operand, span)?).map_err(|_| {
                            self.shape_fault("substring", "a start beyond the address space", span)
                        })?
                    }
                    None => 0,
                };
                let end = match end {
                    Some(operand) => {
                        u64::try_from(self.int_argument(operand, span)?).map_err(|_| {
                            self.shape_fault("substring", "an end beyond the address space", span)
                        })?
                    }
                    None => length,
                };
                let boundary = |offset: u64| -> Result<(), VmError> {
                    if offset > length {
                        return Err(self.panic(
                            "a substring range must not exceed the string".to_owned(),
                            None,
                            span,
                        ));
                    }
                    let byte = self.text_byte(&text, offset, span)?;
                    if byte & 0xc0 == 0x80 {
                        return Err(self.panic(
                            seal_methods::STR_CHAR_AT_NOT_BOUNDARY.to_owned(),
                            None,
                            span,
                        ));
                    }
                    Ok(())
                };
                boundary(start)?;
                if end < length {
                    boundary(end)?;
                }
                self.substring(&text, start, end)
            }
            StrViewKind::Bytes => {
                let length = text.len();
                self.byte_slice(&text, 0, length, span)
            }
            StrViewKind::FromBytes => Ok(match text {
                Text::Heap {
                    target,
                    offset,
                    length,
                } => ConstValue::Slice {
                    target,
                    offset,
                    length,
                    element: self.env.types().uint_ty(seal_ty::UintTy::U8),
                },
                Text::Interned { value, offset, .. } => {
                    let target = self.static_bytes(value, span)?;
                    ConstValue::Slice {
                        target,
                        offset,
                        length: self.env.interner().resolve(value).len() as u64,
                        element: self.env.types().uint_ty(seal_ty::UintTy::U8),
                    }
                }
            }),
        }
    }

    /// Rebuilds a checked reference around a raw pointer's bits.
    pub(crate) fn view(
        &mut self,
        value: ConstValue,
        kind: RefKind,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, VmError> {
        let TyKind::Ref { pointee, .. } = self.kind(ty) else {
            return Err(self.unsupported("a view whose type is not a reference", span));
        };
        Ok(match value {
            ConstValue::RawPtr { target, offset, .. } => ConstValue::Ref {
                target,
                offset,
                pointee,
                kind,
            },
            ConstValue::RawSlice {
                target,
                offset,
                length,
                ..
            } => {
                let TyKind::Slice { element } = self.kind(pointee) else {
                    return Err(self.shape_fault(
                        "slice view",
                        "a pointee that is not a slice",
                        span,
                    ));
                };
                ConstValue::Slice {
                    target,
                    offset,
                    length,
                    element,
                }
            }
            ConstValue::RawStr { value, .. } => ConstValue::Str { value, ty },
            ConstValue::RawStrData { value, offset, .. } => {
                let text = Text::Interned {
                    value,
                    offset,
                    length: (self.env.interner().resolve(value).len() as u64)
                        .saturating_sub(offset),
                };
                self.substring(&text, 0, text.len())?
            }
            ConstValue::Slice { .. } | ConstValue::Str { .. } => value,
            other => {
                return Err(self.shape_fault("view", crate::store::shape(&other), span));
            }
        })
    }
}
