//! String and byte view construction during constant evaluation.
//!
//! `str::as_bytes` produces a `*[u8]` view of interned text. The evaluator
//! materializes those bytes into a promoted allocation so every slice consumer
//! (indexing, `len`, raw-pointer methods, code generation) sees the same typed
//! value as a runtime slice. Checked substrings and `as_str_unchecked` rebuild
//! an interned `*str`, so they need no allocation.

use seal_mir::{Place, StrViewKind};
use seal_span::Span;
use seal_ty::{TyId, TyKind, UintTy};

use super::*;
use crate::place;

impl<'a> Interpreter<'a> {
    /// Evaluates one `StrView` rvalue with the semantics of its runtime method.
    pub(super) fn eval_str_view(
        &mut self,
        kind: StrViewKind,
        base: &Place,
        start: Option<&Operand>,
        end: Option<&Operand>,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let resolved = self.resolve_place(base, span, PlaceAccess::Read)?;
        let base_value = self.read_place(&resolved, span)?;
        match kind {
            StrViewKind::Bytes => {
                let ConstValue::Str { value, .. } = base_value else {
                    return self.internal("a byte view base is not a string pointer", span);
                };
                let bytes = self.interner.resolve(value).as_bytes().to_vec();
                self.make_byte_slice(bytes, ty, span)
            }
            StrViewKind::Substring => {
                let ConstValue::Str { value, .. } = base_value else {
                    return self.internal("a substring view base is not a string pointer", span);
                };
                let text = self.interner.resolve(value).to_owned();
                let length = text.len() as u64;
                if (start.is_some(), end.is_some()) != (true, true) {
                    return self.internal("a substring view has an incomplete byte range", span);
                }
                let start = self.view_bound(start, span)?;
                let end = self.view_bound(end, span)?;
                if start > end {
                    return Err(self.error(
                        EvalErrorKind::Panic("slice range starts after it ends".to_owned()),
                        span,
                    ));
                }
                if end > length {
                    return Err(self.error(
                        EvalErrorKind::Panic("slice range end is out of bounds".to_owned()),
                        span,
                    ));
                }
                let start_usize = start as usize;
                let end_usize = end as usize;
                if !text.is_char_boundary(start_usize) {
                    return Err(self.error(
                        EvalErrorKind::Panic("slice range starts inside a character".to_owned()),
                        span,
                    ));
                }
                if !text.is_char_boundary(end_usize) {
                    return Err(self.error(
                        EvalErrorKind::Panic("slice range ends inside a character".to_owned()),
                        span,
                    ));
                }
                let value = self.interner.intern(&text[start_usize..end_usize]);
                Ok(ConstValue::Str { value, ty })
            }
            StrViewKind::FromBytes => {
                let bytes = self.read_slice_bytes(&base_value, span)?;
                let text = std::str::from_utf8(&bytes).map_err(|_| {
                    self.error(
                        EvalErrorKind::Panic("as_str_unchecked received invalid UTF-8".to_owned()),
                        span,
                    )
                })?;
                let value = self.interner.intern(text);
                Ok(ConstValue::Str { value, ty })
            }
        }
    }

    fn view_bound(&mut self, bound: Option<&Operand>, span: Span) -> Result<u64, EvalError> {
        let Some(bound) = bound else {
            return Err(self.error(
                EvalErrorKind::Internal("a substring view is missing a bound".to_owned()),
                span,
            ));
        };
        let value = self.read_operand(bound, span)?;
        let bound = self.as_u128(&value, span)?;
        u64::try_from(bound).map_err(|_| {
            self.error(
                EvalErrorKind::Internal("substring bound exceeds 64 bits".to_owned()),
                span,
            )
        })
    }

    /// Stores `bytes` in a promoted `[u8; N]` allocation and returns the slice.
    fn make_byte_slice(
        &mut self,
        bytes: Vec<u8>,
        ty: TyId,
        span: Span,
    ) -> Result<ConstValue, EvalError> {
        let element = self.byte_element(ty, span)?;
        let element_ty = self.tcx.uint_ty(UintTy::U8);
        if element != element_ty {
            return self.internal("a byte view does not have a `u8` element", span);
        }
        let length = bytes.len() as u64;
        let array_ty = self.tcx.array_ty(element_ty, length);
        let layout = self
            .layout
            .layout_of(array_ty)
            .map_err(|error| self.error(EvalErrorKind::Internal(error.to_string()), span))?;
        let owner = self.current_owner().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("view outside a frame".to_owned()),
                span,
            )
        })?;
        let index = {
            let entry = self.promoted.entry(owner).or_insert(0);
            let index = *entry;
            *entry += 1;
            index
        };
        let values = bytes
            .into_iter()
            .map(|byte| ConstValue::Int {
                bits: u128::from(byte),
                ty: element_ty,
            })
            .collect();
        let allocation = self.allocate(
            array_ty,
            Some(ConstValue::Array(values)),
            false,
            AllocSource::Promoted { owner, index },
            layout.size(),
            span,
        )?;
        Ok(ConstValue::Slice {
            target: allocation,
            offset: 0,
            length,
            element: element_ty,
        })
    }

    fn byte_element(&self, ty: TyId, span: Span) -> Result<TyId, EvalError> {
        let TyKind::Ref { pointee, .. } = self.tcx.kind(ty) else {
            return self.internal("a byte view result is not a reference", span);
        };
        let TyKind::Slice { element } = self.tcx.kind(pointee) else {
            return self.internal("a byte view result does not view a slice", span);
        };
        Ok(element)
    }

    /// Reads every byte of a `*[u8]` value in declaration order.
    fn read_slice_bytes(&self, value: &ConstValue, span: Span) -> Result<Vec<u8>, EvalError> {
        let ConstValue::Slice {
            target,
            offset,
            length,
            element,
        } = value
        else {
            return Err(self.error(
                EvalErrorKind::Internal("a string view base is not a byte slice".to_owned()),
                span,
            ));
        };
        let element_ty = self.tcx.uint_ty(UintTy::U8);
        if *element != element_ty {
            return Err(self.error(
                EvalErrorKind::Internal("a string view base does not hold `u8`".to_owned()),
                span,
            ));
        }
        let allocation = &self.memory[*target];
        let root = allocation.value.as_ref().ok_or_else(|| {
            self.error(
                EvalErrorKind::Internal("read of an uninitialized slice base".to_owned()),
                span,
            )
        })?;
        let mut bytes = Vec::with_capacity(*length as usize);
        for index in 0..*length {
            let byte_offset = offset.checked_add(index).ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("slice byte offset overflows".to_owned()),
                    span,
                )
            })?;
            if byte_offset >= allocation.size {
                return Err(self.error(
                    EvalErrorKind::Internal("slice extends past its allocation".to_owned()),
                    span,
                ));
            }
            let path = place::locate_view(
                self.tcx,
                &self.layout,
                root,
                allocation.ty,
                element_ty,
                byte_offset,
            )
            .ok_or_else(|| {
                self.error(
                    EvalErrorKind::Internal("slice element has no stored byte".to_owned()),
                    span,
                )
            })?;
            let Some(ConstValue::Int { bits, ty }) = place::read_at(root, &path) else {
                return Err(self.error(
                    EvalErrorKind::Internal("slice element is not an integer".to_owned()),
                    span,
                ));
            };
            if *ty != element_ty {
                return Err(self.error(
                    EvalErrorKind::Internal("slice element has the wrong type".to_owned()),
                    span,
                ));
            }
            bytes.push(*bits as u8);
        }
        Ok(bytes)
    }
}
