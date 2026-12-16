//! Semantic tests for const generic parameters, arguments, and substitution.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_symbol::Interner;

use crate::generics::Generics;
use crate::{AdtKind, ConstArg, ConstScalar, GenericArg, InferCtxt, UintTy, UnifyError};

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("test definitions are small")
}

#[test]
fn const_arguments_keep_identity_display_and_concrete_conversion() {
    let ctxt = crate::TyCtxt::new();
    let interner = Interner::new();
    let owner = def(0);
    let usize_ty = ctxt.uint_ty(UintTy::Usize);
    let param = ctxt.push_const_param(def(1), owner, 0, interner.intern("N"), usize_ty);
    ctxt.insert_generics(Generics::new(
        owner,
        None,
        vec![crate::GenericParamDef::new_const(
            def(1),
            param,
            usize_ty,
            interner.intern("N"),
            0,
        )],
    ));
    let int = ctxt.int_ty(crate::IntTy::I32);
    let symbolic = ctxt.array_ty_with(int, ConstArg::Param(param));
    let four = ctxt.array_ty(int, 4);
    let five = ctxt.array_ty(int, 5);
    let four_again = ctxt.array_ty_with(int, ctxt.usize_const(4));

    assert_ne!(symbolic, four);
    assert_ne!(four, five);
    assert_eq!(four, four_again);
    assert!(ctxt.contains_param(symbolic));
    assert_eq!(ctxt.free_const_params(symbolic), vec![param]);
    assert_eq!(
        ctxt.display_with(symbolic, &interner).to_string(),
        "[i32; N]"
    );
    assert_eq!(ctxt.display_with(four, &interner).to_string(), "[i32; 4]");
    assert_eq!(ctxt.const_to_u64(ConstArg::Param(param)), None);
    assert_eq!(ctxt.const_to_u64(ctxt.usize_const(4)), Some(4));

    let negative = ConstArg::Value {
        ty: ctxt.int_ty(crate::IntTy::I32),
        value: ConstScalar::Int(u128::MAX),
    };
    assert_eq!(ctxt.const_to_u64(negative), None);
}

#[test]
fn const_substitution_rebuilds_nested_types_and_arguments() {
    let ctxt = crate::TyCtxt::new();
    let interner = Interner::new();
    let owner = def(10);
    let usize_ty = ctxt.uint_ty(UintTy::Usize);
    let param = ctxt.push_const_param(def(11), owner, 0, interner.intern("N"), usize_ty);
    let u8_ty = ctxt.uint_ty(crate::UintTy::U8);
    let array = ctxt.array_ty_with(u8_ty, ConstArg::Param(param));
    let adt = ctxt.push_adt(def(12), interner.intern("Buffer"), AdtKind::Struct);
    ctxt.set_generic_count(adt, 1);
    let buffer = ctxt.adt_ty_with(
        adt,
        ctxt.generic_substs(&[GenericArg::Const(ConstArg::Param(param))]),
    );
    let nested = ctxt.tuple_ty(&[array, buffer]);
    assert_eq!(ctxt.free_const_params(nested), vec![param]);

    let substs = ctxt.generic_substs(&[GenericArg::Const(ctxt.usize_const(3))]);
    let substituted_array = ctxt.substitute(array, substs);
    assert_eq!(substituted_array, ctxt.array_ty(u8_ty, 3));
    let substituted_buffer = ctxt.substitute(buffer, substs);
    assert_eq!(
        substituted_buffer,
        ctxt.adt_ty_with(
            adt,
            ctxt.generic_substs(&[GenericArg::Const(ctxt.usize_const(3))])
        )
    );
    assert!(!ctxt.contains_param(substituted_array));
    assert!(ctxt.free_const_params(substituted_buffer).is_empty());
}

#[test]
fn template_matching_binds_const_parameters_and_rejects_repeated_mismatch() {
    let ctxt = crate::TyCtxt::new();
    let interner = Interner::new();
    let owner = def(20);
    let usize_ty = ctxt.uint_ty(UintTy::Usize);
    let param = ctxt.push_const_param(def(21), owner, 0, interner.intern("N"), usize_ty);
    let u8_ty = ctxt.uint_ty(crate::UintTy::U8);
    let symbolic = ctxt.array_ty_with(u8_ty, ConstArg::Param(param));
    let actual = ctxt.array_ty(u8_ty, 4);

    let mut types = FxHashMap::default();
    let mut consts = FxHashMap::default();
    assert!(crate::match_template_with_consts(
        &ctxt,
        symbolic,
        actual,
        &mut types,
        &mut consts
    ));
    assert_eq!(consts.get(&param), Some(&ctxt.usize_const(4)));

    let adt = ctxt.push_adt(def(22), interner.intern("Pair"), AdtKind::Struct);
    ctxt.set_generic_count(adt, 2);
    let repeated = ctxt.adt_ty_with(
        adt,
        ctxt.generic_substs(&[
            GenericArg::Const(ConstArg::Param(param)),
            GenericArg::Const(ConstArg::Param(param)),
        ]),
    );
    let conflicting = ctxt.adt_ty_with(
        adt,
        ctxt.generic_substs(&[
            GenericArg::Const(ctxt.usize_const(4)),
            GenericArg::Const(ctxt.usize_const(5)),
        ]),
    );
    let mut types = FxHashMap::default();
    let mut consts = FxHashMap::default();
    assert!(!crate::match_template_with_consts(
        &ctxt,
        repeated,
        conflicting,
        &mut types,
        &mut consts
    ));
}

#[test]
fn const_inference_unifies_and_reports_a_mismatch() {
    let ctxt = crate::TyCtxt::new();
    let mut infer = InferCtxt::new();
    let var = infer.fresh_const_var();
    let four = ctxt.usize_const(4);
    let five = ctxt.usize_const(5);
    assert!(matches!(var, ConstArg::Infer(_)));
    assert_eq!(infer.unify_const(&ctxt, var, four), Ok(()));
    assert_eq!(infer.resolve_const_deep(var), four);
    assert_eq!(
        infer.unify_const(&ctxt, var, five),
        Err(UnifyError::ConstMismatch {
            expected: four,
            found: five
        })
    );
    let kind = infer.unify_generic(
        &ctxt,
        GenericArg::Type(ctxt.uint_ty(crate::UintTy::U8)),
        GenericArg::Const(four),
    );
    assert!(matches!(kind, Err(UnifyError::KindMismatch { .. })));
}
