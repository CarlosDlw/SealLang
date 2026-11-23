//! HIR lowering for the `raw_view` builtin.

use crate::{ExprKind, Res};

use super::support::{Fixture, function, lower_clean, tail};

#[test]
fn raw_view_lowers_to_the_builtin_node() {
    // The node stores one source expression, so lowering cannot duplicate the
    // call. Runtime single evaluation is covered by the codegen test
    // `a_raw_view_evaluates_its_source_once`.
    let (fixture, hir) =
        lower_clean("func f(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }");
    let (_, body) = function(&fixture, &hir, "f");
    let ExprKind::Unsafe { block } = hir.expr(tail(&hir, body)).kind else {
        panic!("expected the unsafe block");
    };
    let view = hir.block(block).tail.expect("the unsafe block has a tail");
    let ExprKind::RawView { source } = hir.expr(view).kind else {
        panic!("expected the raw_view builtin");
    };
    assert!(matches!(
        hir.expr(source).kind,
        ExprKind::Path {
            res: Res::Local(_),
            ..
        }
    ));
}

#[test]
fn raw_view_arity_and_type_arguments_are_rejected() {
    let fixture = Fixture::new("func f(pointer: *raw i32) -> *i32 { unsafe { raw_view() } }");
    let _ = fixture.lower();
    fixture.expect("E3008", "exactly one argument");

    let fixture =
        Fixture::new("func f(pointer: *raw i32) -> *i32 { unsafe { raw_view::<i32>(pointer) } }");
    let _ = fixture.lower();
    fixture.expect("E2053", "not generic");
}

#[test]
fn a_user_raw_view_shadows_the_builtin() {
    let (fixture, hir) = lower_clean(
        "func raw_view(pointer: *raw i32) -> *i32 { unsafe { &*pointer } }\n\
         func f(pointer: *raw i32) -> *i32 { raw_view(pointer) }",
    );
    let (_, body) = function(&fixture, &hir, "f");
    let ExprKind::Call { callee, args } = &hir.expr(tail(&hir, body)).kind else {
        panic!("expected a normal call");
    };
    assert!(matches!(
        hir.expr(*callee).kind,
        ExprKind::Path {
            res: Res::Function(_),
            ..
        }
    ));
    assert_eq!(args.len(), 1);
}
