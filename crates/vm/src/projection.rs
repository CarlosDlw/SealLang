//! Type-level projection queries.
//!
//! Each answers what a projection names: the declaration index the MIR keeps, and
//! the type stored there. They are pure functions over `TyCtxt`, so a missing
//! member or a wrong aggregate kind is the caller's fault to raise and can be
//! tested without a machine.

use seal_def::DefId;
use seal_ty::{TyCtxt, TyId, TyKind, VariantIdx};

/// Returns a struct field's declaration index and type.
pub(crate) fn struct_field(tcx: &TyCtxt, ty: TyId, field: DefId) -> Option<(usize, TyId)> {
    let TyKind::Adt { adt, args } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    let index = declaration
        .fields
        .iter()
        .position(|candidate| candidate.def == field)?;
    let next = tcx.field_ty(adt, args, field)?;
    Some((index, next))
}

/// Returns a variant field's declaration index and type.
pub(crate) fn variant_field(
    tcx: &TyCtxt,
    ty: TyId,
    variant: VariantIdx,
    field: DefId,
) -> Option<(usize, TyId)> {
    let TyKind::Adt { adt, args } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    let variant_def = declaration.variants.get(variant.index() as usize)?;
    let index = variant_def
        .fields
        .iter()
        .position(|candidate| candidate.def == field)?;
    let next = tcx.variant_field_ty(adt, args, variant, field)?;
    Some((index, next))
}

/// Returns a tuple element's type.
pub(crate) fn tuple_element(tcx: &TyCtxt, ty: TyId, index: u32) -> Option<TyId> {
    let TyKind::Tuple(tuple) = tcx.kind(ty) else {
        return None;
    };
    tcx.tuple_element(tuple, index as usize)
}

/// Returns a union field's type.
pub(crate) fn union_field(tcx: &TyCtxt, ty: TyId, field: DefId) -> Option<TyId> {
    let TyKind::Adt { adt, args } = tcx.kind(ty) else {
        return None;
    };
    if !tcx.adt(adt).is_union() {
        return None;
    }
    tcx.field_ty(adt, args, field)
}

/// Returns the element type of an array or slice.
pub(crate) fn element_ty(tcx: &TyCtxt, ty: TyId) -> Option<TyId> {
    match tcx.kind(ty) {
        TyKind::Array { element, .. } | TyKind::Slice { element } => Some(element),
        _ => None,
    }
}
