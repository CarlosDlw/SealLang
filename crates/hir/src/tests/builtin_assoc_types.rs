//! Compiler-provided traits can declare associated types.
//!
//! The installers in `crate::builtin` are the only entry point a reserved
//! protocol has. These tests prove the associated-type half of that entry point
//! keeps the declaration indexed, the method signature pointed at the
//! projection, and the sizedness rule identical to a source declaration.

use crate::builtin::{
    build_method, create_assoc_type, create_trait, install_assoc_type, install_trait_definition,
    param_ty,
};
use crate::tests::support::Fixture;
use seal_ty::{Bound, RefKind, Sizedness, TraitMethodReceiver, TyKind};

#[test]
fn a_reserved_trait_declares_and_installs_an_associated_type() {
    let fixture = Fixture::new("");
    let mut hir = fixture.lower();
    let interner = &fixture.interner;
    let (trait_def, generics) = create_trait(&mut hir, interner, "Container", &[]);
    let self_ty = param_ty(&hir, trait_def, 0);
    let item = create_assoc_type(&mut hir, interner, trait_def, "Item", Vec::new());
    let item_ty = hir
        .ty_ctxt()
        .projection_ty(item.def, self_ty, hir.ty_ctxt().empty_substs());
    let (_first, first) = build_method(
        &mut hir,
        interner,
        trait_def,
        "first",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        }),
        Vec::new(),
        item_ty,
    );
    install_trait_definition(
        &mut hir,
        interner,
        "Container",
        trait_def,
        generics,
        Vec::new(),
        vec![first],
    );
    install_assoc_type(&mut hir, trait_def, item.clone());

    let declaration = hir
        .ty_ctxt()
        .trait_def(trait_def)
        .expect("the compiler-provided trait is installed");
    assert_eq!(declaration.assoc_types.len(), 1);
    assert_eq!(declaration.assoc_types[0].name, interner.intern("Item"));
    assert_eq!(declaration.methods[0].signature.ret, item_ty);
    assert_eq!(declaration.assoc_types[0].sizedness(), Sizedness::Sized);

    let indexed = hir
        .ty_ctxt()
        .assoc_type_def(item.def)
        .expect("the associated type is indexed by its own definition");
    assert_eq!(indexed.def, item.def);
    assert!(matches!(
        hir.ty_ctxt().kind(item_ty),
        TyKind::Projection { .. }
    ));
}

#[test]
fn a_reserved_declaration_keeps_its_bounds() {
    let fixture = Fixture::new("");
    let mut hir = fixture.lower();
    let interner = &fixture.interner;
    let (trait_def, _generics) = create_trait(&mut hir, interner, "Container", &[]);
    let item = create_assoc_type(
        &mut hir,
        interner,
        trait_def,
        "Item",
        vec![Bound::Sized { relaxed: true }],
    );

    assert_eq!(item.name, interner.intern("Item"));
    assert_eq!(item.sizedness(), Sizedness::MaybeUnsized);
}
