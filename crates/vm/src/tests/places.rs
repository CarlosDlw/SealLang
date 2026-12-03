//! Places: tuples, arrays, structs, enums, and references to locals.

use super::support::{Arg, Fixture, boolean, int};

#[test]
fn tuple_construction_keeps_order() {
    let fixture = Fixture::clean(
        "func pair() -> (i32, i32) { (1, 2) } \
         func second() -> i32 { let p = pair(); p.1 }",
    );
    assert_eq!(int(&fixture.call("second", &[]).expect("second")), 2);
}

#[test]
fn tuple_equality_compares_every_element() {
    let fixture =
        Fixture::clean("func same(left: i32, right: i32) -> bool { (left, 2) == (right, 2) }");
    assert!(boolean(
        &fixture
            .call("same", &[Arg::Int(1), Arg::Int(1)])
            .expect("equal")
    ));
    assert!(!boolean(
        &fixture
            .call("same", &[Arg::Int(1), Arg::Int(2)])
            .expect("different")
    ));
}

#[test]
fn array_index_reads_the_selected_element() {
    let fixture = Fixture::clean(
        "func pick(values: [i32; 3], index: usize) -> i32 { values[index] } \
         func second() -> i32 { pick([10, 20, 30], 1) }",
    );
    assert_eq!(int(&fixture.call("second", &[]).expect("indexed")), 20);
}

#[test]
fn array_repeat_fills_every_element() {
    let fixture = Fixture::clean(
        "func total() -> i32 { \
             let values = [7; 3]; \
             values[0] + values[1] + values[2] \
         }",
    );
    assert_eq!(int(&fixture.call("total", &[]).expect("repeated")), 21);
}

#[test]
fn an_array_copy_leaves_the_original_usable() {
    let fixture = Fixture::clean(
        "func total() -> i32 { \
             let values = [1, 2, 3]; \
             let copy = values; \
             copy[0] + values[2] \
         }",
    );
    assert_eq!(int(&fixture.call("total", &[]).expect("copied")), 4);
}

#[test]
fn a_struct_field_round_trips() {
    let fixture = Fixture::clean(
        "struct Point { x: i32, y: i32 } \
         func adjust(value: i32) -> i32 { \
             let mut point = Point { x: value, y: 1 }; \
             point.y = point.y + 1; \
             point.x + point.y \
         }",
    );
    assert_eq!(
        int(&fixture.call("adjust", &[Arg::Int(40)]).expect("field")),
        42
    );
}

#[test]
fn a_nested_projection_reads_the_inner_field() {
    let fixture = Fixture::clean(
        "struct Point { x: i32, y: i32 } \
         struct Segment { start: Point, end: Point } \
         func width() -> i32 { \
             let segment = Segment { start: Point { x: 0, y: 0 }, end: Point { x: 9, y: 0 } }; \
             segment.end.x - segment.start.x \
         }",
    );
    assert_eq!(int(&fixture.call("width", &[]).expect("nested")), 9);
}

#[test]
fn a_struct_equality_compares_every_field() {
    let fixture = Fixture::clean(
        "struct Pair { left: i32, right: i32 } \
         func same(value: i32) -> bool { \
             let one = Pair { left: value, right: 2 }; \
             let two = Pair { left: 1, right: 2 }; \
             one == two \
         }",
    );
    assert!(boolean(
        &fixture.call("same", &[Arg::Int(1)]).expect("equal")
    ));
    assert!(!boolean(
        &fixture.call("same", &[Arg::Int(3)]).expect("different")
    ));
}

#[test]
fn an_enum_equality_compares_the_tag_first() {
    let fixture = Fixture::clean(
        "enum Signal { Stop, Go(i32) } \
         func compare(first: i32, second: i32) -> bool { Signal::Go(first) == Signal::Go(second) }",
    );
    assert!(boolean(
        &fixture
            .call("compare", &[Arg::Int(1), Arg::Int(1)])
            .expect("equal")
    ));
    assert!(!boolean(
        &fixture
            .call("compare", &[Arg::Int(1), Arg::Int(2)])
            .expect("different")
    ));
}

#[test]
fn a_reference_to_a_local_reads_the_value() {
    let fixture =
        Fixture::clean("func read() -> i32 { let value = 5; let reference = &value; *reference }");
    assert_eq!(int(&fixture.call("read", &[]).expect("dereferenced")), 5);
}

#[test]
fn an_exclusive_reference_writes_through() {
    let fixture = Fixture::clean(
        "func write() -> i32 { \
             let mut value = 5; \
             let reference = &mut value; \
             *reference = 7; \
             value \
         }",
    );
    assert_eq!(int(&fixture.call("write", &[]).expect("written")), 7);
}

#[test]
fn strings_compare_by_content() {
    let fixture = Fixture::clean(
        "func equal() -> bool { \"seal\" == \"seal\" } \
         func different() -> bool { \"seal\" == \"sea\" }",
    );
    assert!(boolean(&fixture.call("equal", &[]).expect("equal")));
    assert!(!boolean(
        &fixture.call("different", &[]).expect("different")
    ));
}

#[test]
fn string_contents_are_compared_through_a_reference() {
    let fixture = Fixture::clean(
        "func same(left: *str, right: *str) -> bool { left == right } \
         func run() -> bool { same(\"seal\", \"seal\") } \
         func run_different() -> bool { same(\"seal\", \"sea\") }",
    );
    assert!(boolean(&fixture.call("run", &[]).expect("equal")));
    assert!(!boolean(
        &fixture.call("run_different", &[]).expect("different")
    ));
}
