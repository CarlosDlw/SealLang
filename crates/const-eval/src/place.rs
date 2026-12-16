//! Navigating compiler-owned values as if they were memory.
//!
//! References store a byte offset instead of a path, so every dereference locates
//! the sub-value again from the allocation root and the type layout. This keeps
//! the public value representation identical to what code generation consumes.

use seal_def::DefId;
use seal_layout::LayoutCtxt;
use seal_ty::{TyCtxt, TyId, TyKind, VariantIdx};

use crate::value::{AllocId, ConstValue};

/// One step into a value tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStep {
    /// A struct or tuple-struct field, by declaration index.
    Field(usize),
    /// A union's active field, by definition.
    UnionField(DefId),
    /// A tuple element, by position.
    TupleField(usize),
    /// An enum variant field, by declaration index inside the variant.
    VariantField(usize),
    /// An array element, by position.
    Index(usize),
}

/// A place resolved to an allocation and a byte offset.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPlace {
    /// The allocation that owns the storage.
    pub alloc: AllocId,
    /// Byte offset from the allocation's start.
    pub offset: u64,
    /// The type stored at the place.
    pub ty: TyId,
    /// The steps from the allocation's root value.
    pub path: Vec<PathStep>,
    /// Set when the place views a slice and `ty` is the unsized slice type.
    pub slice: Option<TyId>,
    /// The slice length, present exactly when `slice` is set.
    pub slice_len: Option<u64>,
}

impl ResolvedPlace {
    /// Returns the resolved place with an empty path at `alloc`.
    pub fn at(alloc: AllocId, ty: TyId) -> Self {
        Self {
            alloc,
            offset: 0,
            ty,
            path: Vec::new(),
            slice: None,
            slice_len: None,
        }
    }
}

/// Returns the value at `path`, if the tree has that shape.
pub(crate) fn read_at<'a>(root: &'a ConstValue, path: &[PathStep]) -> Option<&'a ConstValue> {
    let Some((step, rest)) = path.split_first() else {
        return Some(root);
    };
    let next = match (step, root) {
        (PathStep::Field(index), ConstValue::Struct { fields, .. })
        | (PathStep::VariantField(index), ConstValue::Variant { fields, .. }) => {
            &fields.get(*index)?.1
        }
        (
            PathStep::UnionField(field),
            ConstValue::Union {
                field: active,
                value: payload,
                ..
            },
        ) => {
            if field != active {
                return None;
            }
            payload.as_ref()
        }
        (PathStep::TupleField(index), ConstValue::Tuple(elements)) => elements.get(*index)?,
        (PathStep::Index(index), ConstValue::Array(elements)) => elements.get(*index)?,
        _ => return None,
    };
    read_at(next, rest)
}

/// Returns the mutable value at `path`.
pub(crate) fn slot_at_mut<'a>(
    root: &'a mut ConstValue,
    path: &[PathStep],
) -> Option<&'a mut ConstValue> {
    let Some((step, rest)) = path.split_first() else {
        return Some(root);
    };
    let next = match (step, root) {
        (PathStep::Field(index), ConstValue::Struct { fields, .. })
        | (PathStep::VariantField(index), ConstValue::Variant { fields, .. }) => {
            &mut fields.get_mut(*index)?.1
        }
        (
            PathStep::UnionField(field),
            ConstValue::Union {
                field: active,
                value: payload,
                ..
            },
        ) => {
            if field != active {
                return None;
            }
            &mut **payload
        }
        (PathStep::TupleField(index), ConstValue::Tuple(elements)) => elements.get_mut(*index)?,
        (PathStep::Index(index), ConstValue::Array(elements)) => elements.get_mut(*index)?,
        _ => return None,
    };
    slot_at_mut(next, rest)
}

/// Writes `new` at `path`, returning `false` if the tree has another shape.
///
/// A union field write is special: writing the active field replaces its value,
/// and writing any other field makes that field active and replaces the payload.
/// Both are sound because every union field starts at offset zero and the
/// inactive value was never materialized.
pub(crate) fn write_at(root: &mut ConstValue, path: &[PathStep], new: ConstValue) -> bool {
    if let Some((PathStep::UnionField(field), prefix)) = path.split_last()
        && let Some(ConstValue::Union {
            field: active,
            value,
            ..
        }) = slot_at_mut(root, prefix)
    {
        *active = *field;
        **value = new;
        return true;
    }
    match slot_at_mut(root, path) {
        Some(slot) => {
            *slot = new;
            true
        }
        None => false,
    }
}

/// Returns the path of the value of type `view` that starts at byte `offset`.
///
/// The stored tree keeps declaration types, while a pointer or reference may
/// view the same bytes through a different type: a raw pointer into a union, a
/// reference to the payload of a transparent storage wrapper, or an element of
/// an array. At offset zero the view may name the whole container, so the
/// search first checks whether the container itself has the viewed type; if it
/// does not, it descends through the active union field, the member that covers
/// the offset, or the array element until it reaches a value whose stored type
/// is `view`.
///
/// Requiring the stored type to match is what makes a pointer to `T` into a
/// `ManuallyDrop<T>` field address the inner `T` rather than the wrapper. A
/// layout-only search would stop at offset zero on the wrapper and hand its
/// struct value to code that expects `T`.
pub(crate) fn locate_view(
    tcx: &TyCtxt,
    layout: &LayoutCtxt<'_>,
    root: &ConstValue,
    container: TyId,
    view: TyId,
    offset: u64,
) -> Option<Vec<PathStep>> {
    if offset == 0 && container == view {
        return Some(Vec::new());
    }
    match (tcx.kind(container), root) {
        (TyKind::Adt { adt, args, .. }, ConstValue::Union { field, value, .. }) => {
            // Every union field starts at offset zero, so a view into the union
            // always starts inside its active field.
            let field_ty = tcx.field_ty(adt, args, *field)?;
            let mut path = vec![PathStep::UnionField(*field)];
            path.extend(locate_view(tcx, layout, value, field_ty, view, offset)?);
            Some(path)
        }
        (TyKind::Adt { adt, args, .. }, ConstValue::Struct { fields, .. }) => {
            let layouts = layout.field_layouts_with(adt, args).ok()?;
            let declaration = tcx.adt(adt);
            // A member whose declared type is the view is the exact answer.
            for (index, field_layout) in layouts.iter().enumerate() {
                let field = declaration.fields.get(index)?;
                if offset == field_layout.offset && tcx.substitute(field.ty, args) == view {
                    return Some(vec![PathStep::Field(index)]);
                }
            }
            for (index, field_layout) in layouts.iter().enumerate() {
                let size = field_layout.layout.size();
                if offset < field_layout.offset
                    || offset >= field_layout.offset.saturating_add(size)
                {
                    continue;
                }
                let field = declaration.fields.get(index)?;
                let mut path = vec![PathStep::Field(index)];
                path.extend(locate_view(
                    tcx,
                    layout,
                    &fields.get(index)?.1,
                    tcx.substitute(field.ty, args),
                    view,
                    offset - field_layout.offset,
                )?);
                return Some(path);
            }
            None
        }
        (
            TyKind::Adt { adt, args, .. },
            ConstValue::Variant {
                variant, fields, ..
            },
        ) => {
            let enum_layout = layout.enum_layout_with(adt, args).ok()?;
            let variant_layout = enum_layout.variants.get(variant.index() as usize)?;
            let adt_definition = tcx.adt(adt);
            let declaration = adt_definition.variant(*variant)?;
            for (index, field_layout) in variant_layout.fields.iter().enumerate() {
                let field = declaration.fields.get(index)?;
                if offset == field_layout.offset && tcx.substitute(field.ty, args) == view {
                    return Some(vec![PathStep::VariantField(index)]);
                }
            }
            for (index, field_layout) in variant_layout.fields.iter().enumerate() {
                let size = field_layout.layout.size();
                if offset < field_layout.offset
                    || offset >= field_layout.offset.saturating_add(size)
                {
                    continue;
                }
                let field = declaration.fields.get(index)?;
                let mut path = vec![PathStep::VariantField(index)];
                path.extend(locate_view(
                    tcx,
                    layout,
                    &fields.get(index)?.1,
                    tcx.substitute(field.ty, args),
                    view,
                    offset - field_layout.offset,
                )?);
                return Some(path);
            }
            None
        }
        (TyKind::Tuple(tuple), ConstValue::Tuple(elements)) => {
            let layouts = layout.tuple_field_layouts(container).ok()?;
            let tys = tcx.tuple_elements(tuple);
            for (index, field_layout) in layouts.iter().enumerate() {
                if offset == field_layout.offset && *tys.get(index)? == view {
                    return Some(vec![PathStep::TupleField(index)]);
                }
            }
            for (index, field_layout) in layouts.iter().enumerate() {
                let size = field_layout.layout.size();
                if offset < field_layout.offset
                    || offset >= field_layout.offset.saturating_add(size)
                {
                    continue;
                }
                let mut path = vec![PathStep::TupleField(index)];
                path.extend(locate_view(
                    tcx,
                    layout,
                    elements.get(index)?,
                    *tys.get(index)?,
                    view,
                    offset - field_layout.offset,
                )?);
                return Some(path);
            }
            None
        }
        (TyKind::Array { element, length }, ConstValue::Array(elements)) => {
            let element_layout = layout.layout_of(element).ok()?;
            let size = element_layout.size();
            if size == 0 {
                return (offset == 0).then_some(vec![PathStep::Index(0)]);
            }
            let index = offset / size;
            let length = tcx.const_to_u64(length)?;
            if index >= length {
                return None;
            }
            let mut path = vec![PathStep::Index(index as usize)];
            path.extend(locate_view(
                tcx,
                layout,
                elements.get(index as usize)?,
                element,
                view,
                offset % size,
            )?);
            Some(path)
        }
        _ => None,
    }
}

/// Returns the declaration index of `field` inside an enum variant.
pub(crate) fn variant_field_index(
    tcx: &TyCtxt,
    adt: seal_ty::AdtId,
    variant: VariantIdx,
    field: seal_def::DefId,
) -> Option<usize> {
    tcx.adt(adt)
        .variant(variant)?
        .fields
        .iter()
        .position(|candidate| candidate.def == field)
}
