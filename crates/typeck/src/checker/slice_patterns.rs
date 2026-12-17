//! Slice witness rendering and slice-reference detection.
//!
//! Slice coverage itself runs through the shared usefulness engine: a slice
//! pattern is a `Cover::Slice`, and the slice length domain is partitioned into
//! `Ctor::SliceLength` constructors. This module keeps the witness formatting
//! that elides long slices and hides constraints that repeat a scalar domain.

use seal_ty::{TyId, TyKind};

use super::Checker;
use super::exhaustive::Cover;
use super::exhaustive::domains;

impl Checker<'_> {
    /// Returns the element type when `ty` is a reference to a slice.
    pub(super) fn slice_reference_element(&self, ty: TyId) -> Option<TyId> {
        let TyKind::Ref { pointee, .. } = self.hir.ty_ctxt().kind(ty) else {
            return None;
        };
        match self.hir.ty_ctxt().kind(pointee) {
            TyKind::Slice { element } => Some(element),
            _ => None,
        }
    }

    /// Renders one slice witness element, hiding constraints that only repeat
    /// the whole scalar domain.
    fn slice_field_text(&self, cover: &Cover) -> String {
        match cover {
            Cover::IntRange { ty, start, end } => {
                if let Some((low, high)) =
                    domains::scalar_domain(*ty, self.hir.ty_ctxt(), self.pointer_width)
                    && *start == low
                    && *end == high
                {
                    return "_".to_owned();
                }
                self.cover_text(cover)
            }
            Cover::CharRange { start: 0, end } if *end == domains::CHAR_SEGMENTS[1].1 => {
                "_".to_owned()
            }
            _ => self.cover_text(cover),
        }
    }

    /// Renders a slice witness, eliding the middle of a long slice.
    pub(super) fn slice_witness_text(&self, witness: &Cover) -> String {
        let Cover::Array { fields } = witness else {
            return self.cover_text(witness);
        };
        if fields.is_empty() {
            return "[]".to_owned();
        }
        let rendered: Vec<String> = fields
            .iter()
            .map(|field| self.slice_field_text(field))
            .collect();
        if rendered.len() <= 4 {
            format!("[{}]", rendered.join(", "))
        } else {
            format!(
                "[{}, {}, .., {}]",
                rendered[0],
                rendered[1],
                rendered[rendered.len() - 1]
            )
        }
    }
}
