//! Tests for constant references and their substitution.

use seal_def::DefId;
use seal_symbol::Interner;

use crate::{ConstRef, TraitRef, TyCtxt};

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("test definitions are small")
}

fn context() -> (TyCtxt, Interner) {
    (TyCtxt::new(), Interner::new())
}

#[test]
fn a_definition_reference_names_its_own_definition() {
    let (ctxt, _) = context();
    let reference = ConstRef::Def {
        def: def(7),
        substs: ctxt.empty_substs(),
    };
    assert_eq!(reference.constant(), def(7));
}

#[test]
fn a_projection_reference_names_its_declaration() {
    let (ctxt, _) = context();
    let self_ty = ctxt.uint_ty(crate::UintTy::Usize);
    let reference = ConstRef::Projection {
        constant: def(9),
        trait_ref: TraitRef::new(def(3), self_ty, ctxt.empty_substs()),
    };
    assert_eq!(reference.constant(), def(9));
}

#[test]
fn substituting_a_definition_reference_rewrites_its_arguments() {
    let (ctxt, interner) = context();
    let param = ctxt.push_param(def(2), def(1), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let concretely = ctxt.int_ty(crate::IntTy::I32);
    let reference = ConstRef::Def {
        def: def(7),
        substs: ctxt.substs(&[param_ty]),
    };

    let substituted = crate::substitute_const_ref(&ctxt, ctxt.substs(&[concretely]), reference);
    let ConstRef::Def { def: owner, substs } = substituted else {
        panic!("a definition reference stays a definition reference");
    };
    assert_eq!(owner, def(7));
    assert_eq!(
        ctxt.substs_args(substs),
        vec![crate::GenericArg::Type(concretely)]
    );
}

#[test]
fn substituting_a_projection_reference_rewrites_the_trait_reference() {
    let (ctxt, interner) = context();
    let param = ctxt.push_param(def(2), def(1), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let concretely = ctxt.int_ty(crate::IntTy::I64);
    let reference = ConstRef::Projection {
        constant: def(9),
        trait_ref: TraitRef::new(def(3), param_ty, ctxt.substs(&[param_ty])),
    };

    let substituted = crate::substitute_const_ref(&ctxt, ctxt.substs(&[concretely]), reference);
    let ConstRef::Projection {
        constant,
        trait_ref,
    } = substituted
    else {
        panic!("a projection stays a projection");
    };
    assert_eq!(constant, def(9));
    assert_eq!(trait_ref.self_ty, concretely);
    assert_eq!(
        ctxt.substs_args(trait_ref.args),
        vec![crate::GenericArg::Type(concretely)]
    );
}

#[test]
fn substituting_without_arguments_keeps_the_reference_unchanged() {
    let (ctxt, interner) = context();
    let param = ctxt.push_param(def(2), def(1), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let reference = ConstRef::Projection {
        constant: def(9),
        trait_ref: TraitRef::new(def(3), param_ty, ctxt.empty_substs()),
    };
    let substituted = crate::substitute_const_ref(&ctxt, ctxt.empty_substs(), reference);
    assert_eq!(substituted, reference);
}
