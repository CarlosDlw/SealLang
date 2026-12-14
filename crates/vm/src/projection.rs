//! Type-level projection queries.
//!
//! Each answers what a projection names: the declaration index the MIR keeps, and
//! the type stored there. They are pure functions over `TyCtxt`, so a missing
//! member or a wrong aggregate kind is the caller's fault to raise and can be
//! tested without a machine.

use seal_def::DefId;
use seal_layout::LayoutCtxt;
use seal_ty::{SubstsId, TyId, TyKind, TypeView, VariantIdx};

use crate::store::Step;

/// Returns a struct field's declaration index and type.
pub(crate) fn struct_field(tcx: &dyn TypeView, ty: TyId, field: DefId) -> Option<(usize, TyId)> {
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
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
    tcx: &dyn TypeView,
    ty: TyId,
    variant: VariantIdx,
    field: DefId,
) -> Option<(usize, TyId)> {
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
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
pub(crate) fn tuple_element(tcx: &dyn TypeView, ty: TyId, index: u32) -> Option<TyId> {
    let TyKind::Tuple(tuple) = tcx.kind(ty) else {
        return None;
    };
    tcx.tuple_element(tuple, index as usize)
}

/// Returns a union field's instantiated type.
///
/// A union's members are not reached through [`seal_ty::TyCtxt::field_ty`], which
/// answers for structs; the declaration's own field list is the authority, and
/// code generation reads it the same way.
pub(crate) fn union_field_of(
    tcx: &dyn TypeView,
    adt: seal_ty::AdtId,
    args: SubstsId,
    field: DefId,
) -> Option<TyId> {
    let definition = tcx.adt(adt);
    if !definition.is_union() {
        return None;
    }
    let found = definition
        .fields
        .iter()
        .find(|candidate| candidate.def == field)?;
    Some(tcx.substitute(found.ty, args))
}

/// Returns a union field's type, given the union's own type.
pub(crate) fn union_field(tcx: &dyn TypeView, ty: TyId, field: DefId) -> Option<TyId> {
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
        return None;
    };
    union_field_of(tcx, adt, args, field)
}

/// Returns the element type of an array or slice.
pub(crate) fn element_ty(tcx: &dyn TypeView, ty: TyId) -> Option<TyId> {
    match tcx.kind(ty) {
        TyKind::Array { element, .. } | TyKind::Slice { element } => Some(element),
        _ => None,
    }
}

/// Returns the byte offset a path inside a value of `ty` starts at.
///
/// This is the same walk [`crate::place`] takes through a typed value, done with
/// offsets instead of paths: promotion needs it to turn a place inside a slot
/// into a byte address, and using [`seal_layout`] means the address is the one
/// code generation would compute.
pub(crate) fn offset_of_path(
    tcx: &dyn TypeView,
    layouts: &LayoutCtxt<'_>,
    ty: TyId,
    path: &[Step],
) -> Option<u64> {
    let mut current = ty;
    let mut offset = 0u64;
    for step in path {
        let (delta, next) = match (step, tcx.kind(current)) {
            (Step::Field(index), TyKind::Adt { adt, args, .. }) => {
                let layout = layouts.field_layouts_with(adt, args).ok()?;
                let placed = layout.get(*index)?;
                let declaration = tcx.adt(adt);
                let field = declaration.fields.get(*index)?;
                (placed.offset, tcx.field_ty(adt, args, field.def)?)
            }
            (Step::VariantField(variant, index), TyKind::Adt { adt, args, .. }) => {
                let layout = layouts.enum_layout_with(adt, args).ok()?;
                let active = layout.variants.get(variant.index() as usize)?;
                let placed = active.fields.get(*index)?;
                let declaration = tcx.adt(adt);
                let field = declaration
                    .variants
                    .get(variant.index() as usize)?
                    .fields
                    .get(*index)?;
                let next = tcx.variant_field_ty(adt, args, *variant, field.def)?;
                (placed.offset, next)
            }
            (Step::TupleField(index), _) => {
                let layout = layouts.tuple_field_layouts(current).ok()?;
                let field = layout.get(*index)?;
                let TyKind::Tuple(tuple) = tcx.kind(current) else {
                    return None;
                };
                (field.offset, tcx.tuple_element(tuple, *index)?)
            }
            (Step::Index(index), TyKind::Array { element, .. }) => {
                let stride = layouts.layout_of(element).ok()?.size();
                (index.checked_mul(stride)?, element)
            }
            (Step::UnionField(field), TyKind::Adt { adt, args, .. }) => {
                (0, tcx.field_ty(adt, args, *field)?)
            }
            _ => return None,
        };
        offset = offset.checked_add(delta)?;
        current = next;
    }
    Some(offset)
}
