//! Region lists of aggregate literals.
//!
//! A literal names the instance's regions before its fields are checked:
//! `Held<'a> { value: value }` records that the field borrows from `'a`. The
//! list may be written, inherited from the expected type, or inferred from the
//! initializers. Inference is what the RFC calls binding: an initializer that
//! carries a region binds the declared parameter of the field it fills, so a
//! value built from a parameter names that parameter's region and a value built
//! from a literal names `'static`.
//!
//! The borrow checker checks the written entries against the loans the
//! initializers actually carry (`E5020`). This module only decides the list, so
//! it never reports a contract violation on its own.

use seal_def::DefId;
use seal_hir::{ExprKind, HirExprId, Res};
use seal_ty::{AdtId, RegionKind, RegionList, TyId, TyKind, VariantIdx};

use super::Checker;

impl Checker<'_> {
    /// Chooses the region list of one aggregate literal.
    ///
    /// Written arguments win. Otherwise the expected instantiation supplies the
    /// list, and whatever is still open is bound from the initializers. A
    /// parameter no initializer can bind stays erased, which is exactly the
    /// meaning of a type that writes no contract.
    pub(super) fn aggregate_regions(
        &mut self,
        adt: AdtId,
        written: Option<RegionList>,
        expected: Option<TyId>,
        fields: &[(DefId, HirExprId)],
        variant: Option<VariantIdx>,
    ) -> RegionList {
        let owner = self.hir.ty_ctxt().adt(adt).def;
        let declared = self
            .hir
            .generics(owner)
            .map(|generics| generics.regions.len())
            .unwrap_or(0);
        if declared == 0 {
            return RegionList::EMPTY;
        }

        let mut entries: Vec<Option<RegionKind>> = vec![None; declared];
        if let Some(written) = written {
            let items = self.hir.ty_ctxt().region_list_items(written);
            for (position, region) in items.into_iter().enumerate() {
                if let Some(slot) = entries.get_mut(position) {
                    *slot = Some(region);
                }
            }
        } else if let Some(expected) = expected
            && let TyKind::Adt {
                adt: expected_adt,
                regions,
                ..
            } = self.hir.ty_ctxt().kind(expected)
            && expected_adt == adt
        {
            let items = self.hir.ty_ctxt().region_list_items(regions);
            for (position, region) in items.into_iter().enumerate() {
                if let Some(slot) = entries.get_mut(position) {
                    *slot = Some(region);
                }
            }
        }

        for (position, entry) in entries.iter_mut().enumerate() {
            let open = entry.is_none_or(RegionKind::is_inferred);
            if !open {
                continue;
            }
            let parameter = u32::try_from(position).expect("a region index fits in u32");
            *entry = Some(self.bound_region(adt, owner, parameter, fields, variant));
        }

        let resolved: Vec<RegionKind> = entries
            .into_iter()
            .map(|entry| entry.unwrap_or(RegionKind::Erased))
            .collect();
        self.hir.ty_ctxt().region_list(&resolved)
    }

    /// Returns the one region the initializers bind to `parameter`.
    ///
    /// A parameter that several fields mention is bound only when every one of
    /// them carries the same region. Anything else stays erased: the list must
    /// never claim a region the value does not carry.
    fn bound_region(
        &self,
        adt: AdtId,
        owner: DefId,
        parameter: u32,
        fields: &[(DefId, HirExprId)],
        variant: Option<VariantIdx>,
    ) -> RegionKind {
        let tcx = self.hir.ty_ctxt();
        let mut bound: Option<RegionKind> = None;
        for (field, value) in fields {
            let template = match variant {
                Some(variant) => tcx.variant_field(adt, variant, *field),
                None => tcx.field(adt, *field),
            };
            let Some(template) = template else {
                continue;
            };
            let mentions = tcx.regions_of(template.ty).into_iter().any(|region| {
                region
                    .param()
                    .is_some_and(|id| id.def == owner && id.index == parameter)
            });
            if !mentions {
                continue;
            }
            let Some(region) = self.initializer_region(*value) else {
                return RegionKind::Erased;
            };
            match bound {
                Some(existing) if existing != region => return RegionKind::Erased,
                Some(_) => {}
                None => bound = Some(region),
            }
        }
        bound.unwrap_or(RegionKind::Erased)
    }

    /// Returns the region one initializer carries, as far as its type says.
    ///
    /// A program-lifetime value (a literal, a `const`, or a `static`) carries
    /// `'static`. A reference whose type writes no region carries none this
    /// module can name, so the binding stays erased.
    fn initializer_region(&self, value: HirExprId) -> Option<RegionKind> {
        let tcx = self.hir.ty_ctxt();
        let ty = self.results.expr_ty(self.body(), value)?;
        let mut regions = tcx.regions_of(ty);
        if regions.len() == 1 {
            return regions.pop();
        }
        if !regions.is_empty() {
            return None;
        }
        let program_lifetime = match &self.body().expr(value).kind {
            ExprKind::Lit(_) => true,
            ExprKind::Path { res, .. } => matches!(res, Res::Const(_) | Res::Static(_)),
            _ => false,
        };
        program_lifetime.then_some(RegionKind::Static)
    }
}
