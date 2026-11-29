//! The `offset_of` builtin: field-path resolution and layout offsets.

use seal_hir::ExprKind;
use seal_layout::LayoutCtxt;

use super::support::{Fixture, check_clean, check_errors, function, tail};

fn offset_of(source: &str) -> u64 {
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "offset");
    let query = tail(body);
    let ExprKind::OffsetOf { ty, .. } = body.expr(query).kind else {
        panic!("expected an offset query");
    };
    let path = results
        .offset_path(body, query)
        .expect("the offset path was resolved");
    LayoutCtxt::new(hir.ty_ctxt(), 64)
        .offset_of(ty, path)
        .expect("the layout has an offset")
}

#[test]
fn named_fields_follow_the_target_layout() {
    let source = "struct Mixed { byte: u8, word: u64, tail: u16 }\n\
                  func offset() -> usize { offset_of::<Mixed>(word) }";
    assert_eq!(offset_of(source), 8);
    let source = "struct Mixed { byte: u8, word: u64, tail: u16 }\n\
                  func offset() -> usize { offset_of::<Mixed>(tail) }";
    assert_eq!(offset_of(source), 16);
}

#[test]
fn nested_and_tuple_selections_sum_their_offsets() {
    let source = "struct Inner { prefix: u8, value: u64 }\n\
                  struct Outer { first: u8, inner: Inner, pair: (u8, u32) }\n\
                  func offset() -> usize { offset_of::<Outer>(inner.value) }";
    assert_eq!(offset_of(source), 16);

    let source = "struct Outer { first: u8, pair: (u8, u32) }\n\
                  func offset() -> usize { offset_of::<Outer>(pair.1) }";
    assert_eq!(offset_of(source), 8);

    let source = "func offset() -> usize { offset_of::<(u8, u32)>(1) }";
    assert_eq!(offset_of(source), 4);
}

#[test]
fn unions_report_offset_zero_and_generics_use_the_instantiation() {
    let source = "union Slot { byte: u8, word: u64 }\n\
                  func offset() -> usize { offset_of::<Slot>(word) }";
    assert_eq!(offset_of(source), 0);

    let source = "struct Pair<T> { head: u8, tail: T }\n\
                  func offset() -> usize { offset_of::<Pair<u64>>(tail) }";
    assert_eq!(offset_of(source), 8);
}

#[test]
fn a_generic_query_records_a_path_without_requiring_a_concrete_layout() {
    let (fixture, hir, results) = check_clean(
        "struct Pair<T> { head: u8, tail: T }\n\
         func offset<T>() -> usize { offset_of::<Pair<T>>(tail) }",
    );
    let (_, body) = function(&fixture, &hir, "offset");
    assert_eq!(results.offset_path(body, tail(body)), Some(&[1][..]));
}

#[test]
fn a_custom_dst_prefix_has_static_offsets() {
    let source = "\
struct Empty {} \
struct SliceBox<T: ?Sized> { tag: Empty, tail: T } \
func offset() -> usize { offset_of::<SliceBox<[u32]>>(tag) }";
    assert_eq!(offset_of(source), 0);

    let source = "\
struct Inner { flag: u8, value: u8 } \
struct Outer<T: ?Sized> { head: i32, inner: Inner, tail: T } \
func offset() -> usize { offset_of::<Outer<[i32]>>(inner.value) }";
    assert_eq!(offset_of(source), 5);

    let source = "\
struct Inner<T: ?Sized> { flag: u8, tail: T } \
struct Outer<T: ?Sized> { head: i32, inner: Inner<T> } \
func offset() -> usize { offset_of::<Outer<[i32]>>(inner.flag) }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3122", "unsized tail of `Outer<[i32]>`");
}

#[test]
fn a_missing_field_names_the_checked_type() {
    let (fixture, _, _) =
        check_errors("struct Point { x: u8 }\nfunc offset() -> usize { offset_of::<Point>(y) }");
    fixture.expect("E2007", "has no field `y`");
}

#[test]
fn an_enum_has_no_direct_field_to_offset() {
    let (fixture, _, _) = check_errors(
        "enum Choice { One(u8), Two { value: u16 } }\n\
         func offset() -> usize { offset_of::<Choice>(value) }",
    );
    fixture.expect("E3015", "has no direct fields");
}

#[test]
fn unsized_containers_and_out_of_bounds_tuple_indices_are_rejected() {
    let (fixture, _, _) = check_errors("func offset() -> usize { offset_of::<str>(x) }");
    fixture.expect("E3010", "offset query");

    let (fixture, _, _) = check_errors("func offset() -> usize { offset_of::<(u8, u16)>(2) }");
    fixture.expect("E3036", "tuple index 2 is out of bounds");
}

#[test]
fn value_expressions_are_not_field_paths() {
    let (fixture, _, _) =
        check_errors("struct Point { x: u8 }\nfunc offset() -> usize { offset_of::<Point>(x[0]) }");
    fixture.expect("E3117", "does not support array indices");

    let fixture = Fixture::new(
        "struct Point { x: u8 }\nfunc offset() -> usize { offset_of::<Point>(1 + 2) }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3117", "expects a field path");
}

#[test]
fn offset_requires_one_selector_and_one_type_argument() {
    let fixture =
        Fixture::new("struct Point { x: u8 }\nfunc offset() -> usize { offset_of::<Point>() }");
    let _ = fixture.check(64);
    fixture.expect("E3008", "exactly one field path");

    let fixture =
        Fixture::new("struct Point { x: u8 }\nfunc offset() -> usize { offset_of::<Point>(x, x) }");
    let _ = fixture.check(64);
    fixture.expect("E3008", "exactly one field path");

    let fixture = Fixture::new("func offset() -> usize { offset_of() }");
    let _ = fixture.check(64);
    fixture.expect("E2052", "expected 1 type argument");
}
