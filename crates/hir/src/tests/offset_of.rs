//! Lowering of the `offset_of` field-path builtin.

use crate::{ExprKind, OffsetSelector};

use super::support::{Fixture, function, lower_clean, tail};

#[test]
fn a_named_field_lowers_to_an_offset_query() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: u8, y: u64 }\n\
         func offset() -> usize { offset_of::<Point>(y) }",
    );
    let (_, body) = function(&fixture, &hir, "offset");
    let ExprKind::OffsetOf { path, .. } = &hir.expr(tail(&hir, body)).kind else {
        panic!("expected an offset query");
    };
    assert_eq!(path.len(), 1);
    let OffsetSelector::Named { name, .. } = path[0] else {
        panic!("expected a named field");
    };
    assert_eq!(fixture.symbol(name), "y");
}

#[test]
fn a_nested_path_keeps_named_and_tuple_selections_in_order() {
    let (fixture, hir) = lower_clean(
        "struct Inner { value: u16 }\n\
         struct Outer { inner: Inner, pair: (u8, u32) }\n\
         func offset() -> usize { offset_of::<Outer>(pair.1) }",
    );
    let (_, body) = function(&fixture, &hir, "offset");
    let ExprKind::OffsetOf { path, .. } = &hir.expr(tail(&hir, body)).kind else {
        panic!("expected an offset query");
    };
    assert_eq!(path.len(), 2);
    assert!(matches!(
        path[0],
        OffsetSelector::Named { name, .. } if fixture.symbol(name) == "pair"
    ));
    assert!(matches!(path[1], OffsetSelector::Tuple { index: 1, .. }));
}

#[test]
fn a_bare_integer_names_a_tuple_element() {
    let (fixture, hir) = lower_clean("func offset() -> usize { offset_of::<(u8, u16)>(1) }");
    let (_, body) = function(&fixture, &hir, "offset");
    let ExprKind::OffsetOf { path, .. } = &hir.expr(tail(&hir, body)).kind else {
        panic!("expected an offset query");
    };
    assert!(matches!(
        path.as_slice(),
        [OffsetSelector::Tuple { index: 1, .. }]
    ));
}

#[test]
fn an_array_index_is_rejected_as_a_field_path() {
    let fixture = Fixture::new("func offset() -> usize { offset_of::<(u8, u16)>(x[0]) }");
    let hir = fixture.lower();
    fixture.expect("E3117", "does not support array indices");
    let (_, body) = function(&fixture, &hir, "offset");
    assert!(matches!(hir.expr(tail(&hir, body)).kind, ExprKind::Error));
}
