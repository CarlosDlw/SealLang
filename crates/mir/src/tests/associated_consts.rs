//! MIR lowering of associated-constant reads.
//!
//! A read lowers to a constant operand whose reference names either the
//! definition whose initializer is evaluated, or the declaration and the trait
//! reference that selects an implementation. Type checking still rejects the
//! read until the value exists, so these bodies are lowered with that one
//! diagnostic and every assertion is about the operand that reached MIR.

use seal_def::{DefId, DefKind};
use seal_hir::Hir;
use seal_ty::{ConstRef, Instance, TyKind};

use crate::{Body, Operand, Rvalue, Statement, StatementKind, instantiate_body};

use super::support::{Fixture, definition, function, lower_errors};

fn statements(body: &Body) -> Vec<&Statement> {
    body.blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .collect()
}

/// Returns the one constant operand `body` reads.
fn only_const_operand(body: &Body) -> ConstRef {
    let mut found = Vec::new();
    for statement in statements(body) {
        if let StatementKind::Assign {
            rvalue: Rvalue::Use(Operand::Const(reference)),
            ..
        } = &statement.kind
        {
            found.push(*reference);
        }
    }
    assert_eq!(found.len(), 1, "expected exactly one constant read");
    found.pop().expect("the read was collected")
}

fn assoc_const(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    definition(fixture, hir, DefKind::AssocConst, name)
}

#[test]
fn an_inherent_constant_read_is_a_definition_operand() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const ZERO: i32 = 0; } \
        func main() -> i32 { Counter::ZERO }";
    let (fixture, hir, mir) = lower_errors(source);
    let zero = assoc_const(&fixture, &hir, "ZERO");
    let body = function(&fixture, &hir, &mir, "main");
    let ConstRef::Def { def, substs } = only_const_operand(body) else {
        panic!("an inherent constant is already a definition");
    };
    assert_eq!(def, zero);
    assert!(
        hir.ty_ctxt().substs_args(substs).is_empty(),
        "a non-generic implementation supplies no arguments"
    );
    assert_eq!(
        body.local(Body::return_local()).ty,
        hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)
    );
    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some("E3144")),
        "the read is still rejected until its value exists"
    );
}

#[test]
fn an_implementation_constant_read_is_a_projection_operand() {
    let source = "\
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const MAX: i32 = 100; } \
        func main() -> i32 { Counter::MAX }";
    let (fixture, hir, mir) = lower_errors(source);
    let limit = definition(&fixture, &hir, DefKind::Trait, "Limit");
    let declaration = assoc_const(&fixture, &hir, "MAX");
    let counter = definition(&fixture, &hir, DefKind::Struct, "Counter");
    let body = function(&fixture, &hir, &mir, "main");
    let ConstRef::Projection {
        constant,
        trait_ref,
    } = only_const_operand(body)
    else {
        panic!("a trait constant stays a projection until its impl is selected");
    };
    assert_eq!(
        constant, declaration,
        "the reference names the trait declaration, not the impl definition"
    );
    assert_eq!(trait_ref.trait_def, limit);
    assert_eq!(
        trait_ref.self_ty,
        hir.ty_ctxt()
            .adt_ty(hir.adt(counter).expect("the struct is an aggregate"))
    );
}

#[test]
fn an_inherited_default_is_the_same_projection() {
    let source = "\
        trait Limit { const MAX: i32; const MIN: i32 = 0; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const MAX: i32 = 100; } \
        func main() -> i32 { Counter::MIN }";
    let (fixture, hir, mir) = lower_errors(source);
    let declaration = assoc_const(&fixture, &hir, "MIN");
    let body = function(&fixture, &hir, &mir, "main");
    let ConstRef::Projection { constant, .. } = only_const_operand(body) else {
        panic!("a default is selected through the same trait reference");
    };
    assert_eq!(constant, declaration);
}

#[test]
fn a_parameter_read_is_projected_until_instantiation() {
    let source = "\
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const MAX: i32 = 100; } \
        func read<T: Limit>() -> i32 { T::MAX }";
    let (fixture, hir, mir) = lower_errors(source);
    let counter = definition(&fixture, &hir, DefKind::Struct, "Counter");
    let counter_ty = hir
        .ty_ctxt()
        .adt_ty(hir.adt(counter).expect("the struct is an aggregate"));
    let body = function(&fixture, &hir, &mir, "read");
    let ConstRef::Projection { trait_ref, .. } = only_const_operand(body) else {
        panic!("a read through a parameter waits for the instance");
    };
    assert!(
        matches!(hir.ty_ctxt().kind(trait_ref.self_ty), TyKind::Param(_)),
        "the read starts at the parameter"
    );

    let instantiated = instantiate_body(
        &hir,
        body,
        Instance::new(body.owner, hir.ty_ctxt().substs(&[counter_ty])),
    );
    let ConstRef::Projection { trait_ref, .. } = only_const_operand(&instantiated) else {
        panic!("the projection survives substitution");
    };
    assert_eq!(
        trait_ref.self_ty, counter_ty,
        "the self type is the instance's argument"
    );
    assert_eq!(
        instantiated.local(Body::return_local()).ty,
        hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)
    );
}

#[test]
fn a_generic_impl_read_takes_the_instance_arguments() {
    let source = "\
        struct Holder<T> { value: T } \
        impl<T> Holder<T> { const FIRST: i32 = 1; } \
        func read<T>() -> i32 { Holder::<T>::FIRST }";
    let (fixture, hir, mir) = lower_errors(source);
    let first = assoc_const(&fixture, &hir, "FIRST");
    let int = hir.ty_ctxt().int_ty(seal_ty::IntTy::I32);
    let body = function(&fixture, &hir, &mir, "read");
    let ConstRef::Def { def, substs } = only_const_operand(body) else {
        panic!("an inherent constant is a definition");
    };
    assert_eq!(def, first);
    let args = hir.ty_ctxt().substs_args(substs);
    assert_eq!(args.len(), 1, "the impl's one parameter is recorded");
    assert!(
        matches!(hir.ty_ctxt().kind(args[0]), TyKind::Param(_)),
        "the read names the impl's parameter before instantiation"
    );

    let instantiated = instantiate_body(
        &hir,
        body,
        Instance::new(body.owner, hir.ty_ctxt().substs(&[int])),
    );
    let ConstRef::Def { def, substs } = only_const_operand(&instantiated) else {
        panic!("the definition survives substitution");
    };
    assert_eq!(def, first);
    assert_eq!(hir.ty_ctxt().substs_args(substs), vec![int]);
}
