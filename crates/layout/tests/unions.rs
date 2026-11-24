//! Union layout: every field at offset zero, size and alignment from the widest
//! field.

use seal_def::DefId;
use seal_layout::{FieldLayout, Layout, LayoutCtxt, LayoutError};
use seal_symbol::Interner;
use seal_ty::{AdtId, AdtKind, FieldDef, IntTy, TyCtxt, TyId, UintTy};

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("test definitions are small")
}

fn union_adt(
    ctxt: &TyCtxt,
    interner: &Interner,
    name: &str,
    generic_count: u32,
    fields: &[(&str, TyId)],
) -> AdtId {
    let adt = ctxt.push_adt(def(0), interner.intern(name), AdtKind::Union);
    ctxt.set_generic_count(adt, generic_count);
    ctxt.fill_adt(
        adt,
        fields
            .iter()
            .enumerate()
            .map(|(index, (name, ty))| FieldDef {
                def: def(10 + index as u32),
                name: Some(interner.intern(name)),
                ty: *ty,
            })
            .collect(),
    );
    adt
}

fn offsets(layouts: &[FieldLayout]) -> Vec<u64> {
    layouts.iter().map(|field| field.offset).collect()
}

#[test]
fn every_union_field_starts_at_offset_zero() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let int = ctxt.uint_ty(UintTy::U32);
    let long = ctxt.uint_ty(UintTy::U64);
    let byte = ctxt.uint_ty(UintTy::U8);
    let adt = union_adt(
        &ctxt,
        &interner,
        "Value",
        0,
        &[("byte", byte), ("int", int), ("long", long)],
    );
    let layouts = LayoutCtxt::new(&ctxt, 64)
        .field_layouts(adt)
        .expect("the union is sized");
    assert_eq!(offsets(&layouts), [0, 0, 0]);
    assert_eq!(
        layouts.iter().map(|field| field.layout).collect::<Vec<_>>(),
        [Layout::new(1, 1), Layout::new(4, 4), Layout::new(8, 8)]
    );
}

#[test]
fn a_union_is_the_largest_field_rounded_to_the_largest_alignment() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let byte = ctxt.uint_ty(UintTy::U8);
    let int = ctxt.uint_ty(UintTy::U32);
    let array = ctxt.array_ty(byte, 3);
    let adt = union_adt(
        &ctxt,
        &interner,
        "Value",
        0,
        &[("array", array), ("int", int), ("byte", byte)],
    );
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
        Ok(Layout::new(4, 4))
    );

    // Three bytes round up to the four-byte alignment, and a single byte keeps
    // its own alignment.
    let bytes = union_adt(&ctxt, &interner, "Bytes", 0, &[("array", array)]);
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(bytes)),
        Ok(Layout::new(3, 1))
    );
}

#[test]
fn tuples_and_arrays_contribute_their_own_layout() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let byte = ctxt.uint_ty(UintTy::U8);
    let int = ctxt.uint_ty(UintTy::U32);
    let tuple = ctxt.tuple_ty(&[byte, int]);
    let array = ctxt.array_ty(int, 2);
    let adt = union_adt(
        &ctxt,
        &interner,
        "Value",
        0,
        &[("tuple", tuple), ("array", array)],
    );
    let layouts = LayoutCtxt::new(&ctxt, 64)
        .field_layouts(adt)
        .expect("the union is sized");
    assert_eq!(offsets(&layouts), [0, 0]);
    assert_eq!(layouts[0].layout, Layout::new(8, 4));
    assert_eq!(layouts[1].layout, Layout::new(8, 4));
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
        Ok(Layout::new(8, 4))
    );
}

#[test]
fn a_nested_union_keeps_the_inner_layout_at_offset_zero() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let int = ctxt.uint_ty(UintTy::U32);
    let inner = union_adt(&ctxt, &interner, "Inner", 0, &[("int", int)]);
    let inner_ty = ctxt.adt_ty(inner);
    let outer = union_adt(
        &ctxt,
        &interner,
        "Outer",
        0,
        &[("inner", inner_ty), ("tag", int)],
    );
    let layouts = LayoutCtxt::new(&ctxt, 64)
        .field_layouts(outer)
        .expect("the outer union is sized");
    assert_eq!(offsets(&layouts), [0, 0]);
    assert_eq!(layouts[0].layout, Layout::new(4, 4));
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(outer)),
        Ok(Layout::new(4, 4))
    );
}

#[test]
fn zero_sized_fields_still_contribute_their_alignment() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let unit = ctxt.unit_ty();
    let int = ctxt.uint_ty(UintTy::U32);
    let with_unit = union_adt(
        &ctxt,
        &interner,
        "WithUnit",
        0,
        &[("unit", unit), ("int", int)],
    );
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(with_unit)),
        Ok(Layout::new(4, 4))
    );

    let only_unit = union_adt(&ctxt, &interner, "OnlyUnit", 0, &[("unit", unit)]);
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(only_unit)),
        Ok(Layout::new(0, 1))
    );
    let layouts = LayoutCtxt::new(&ctxt, 64)
        .field_layouts(only_unit)
        .expect("a zero-sized union is sized");
    assert_eq!(offsets(&layouts), [0]);
    assert_eq!(layouts[0].layout, Layout::new(0, 1));
}

#[test]
fn generic_arguments_choose_the_union_layout() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let parameter = ctxt.push_param(def(1), def(0), 0, interner.intern("T"));
    let parameter_ty = ctxt.param_ty(parameter);
    let adt = union_adt(
        &ctxt,
        &interner,
        "Slot",
        1,
        &[("value", parameter_ty), ("tag", ctxt.uint_ty(UintTy::U8))],
    );
    let layout = LayoutCtxt::new(&ctxt, 64);
    for (argument, expected) in [
        (ctxt.uint_ty(UintTy::U8), Layout::new(1, 1)),
        (ctxt.uint_ty(UintTy::U32), Layout::new(4, 4)),
        (ctxt.int_ty(IntTy::I64), Layout::new(8, 8)),
    ] {
        let ty = ctxt.adt_ty_with(adt, ctxt.substs(&[argument]));
        assert_eq!(layout.layout_of(ty), Ok(expected));
        let fields = layout
            .field_layouts_with(adt, ctxt.substs(&[argument]))
            .expect("the instantiated union is sized");
        assert_eq!(offsets(&fields), [0, 0]);
        assert_eq!(fields[0].layout.size(), expected.size());
    }
}

#[test]
fn a_recursive_union_is_reported_instead_of_using_infinite_storage() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let adt = ctxt.push_adt(def(0), interner.intern("Node"), AdtKind::Union);
    let self_ty = ctxt.adt_ty(adt);
    ctxt.fill_adt(
        adt,
        vec![FieldDef {
            def: def(1),
            name: Some(interner.intern("next")),
            ty: self_ty,
        }],
    );
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(self_ty),
        Err(LayoutError::Recursive(adt))
    );
}

#[test]
fn the_alignment_of_the_widest_field_pads_the_union() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    // `(u8, u64)` is 16 bytes with 8-byte alignment.
    let wide = ctxt.tuple_ty(&[ctxt.uint_ty(UintTy::U8), ctxt.uint_ty(UintTy::U64)]);
    let narrow = ctxt.uint_ty(UintTy::U8);
    let adt = union_adt(
        &ctxt,
        &interner,
        "Value",
        0,
        &[("wide", wide), ("narrow", narrow)],
    );
    assert_eq!(
        LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
        Ok(Layout::new(16, 8))
    );
}
