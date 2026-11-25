//! Lowering of the `needs_drop::<T>()` type query.

use crate::ExprKind;

use super::support::{Fixture, function, lower_clean, tail};

#[test]
fn a_needs_drop_query_lowers_to_its_dedicated_node() {
    let (fixture, hir) = lower_clean("func query<T>() -> bool { needs_drop::<T>() }");
    let (_, body) = function(&fixture, &hir, "query");
    let ExprKind::NeedsDrop { ty } = hir.expr(tail(&hir, body)).kind else {
        panic!("expected a needs_drop query");
    };
    assert!(matches!(hir.ty_ctxt().kind(ty), seal_ty::TyKind::Param(_)));
}

#[test]
fn needs_drop_takes_one_type_argument_and_no_value_arguments() {
    let fixture = Fixture::new("func query() -> bool { needs_drop::<i32>(1) }");
    let _ = fixture.lower();
    fixture.expect("E3008", "takes no value arguments");

    let fixture = Fixture::new("func query() -> bool { needs_drop() }");
    let _ = fixture.lower();
    fixture.expect("E2052", "expected 1 type argument");
}
