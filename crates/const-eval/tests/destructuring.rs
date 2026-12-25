//! Constant evaluation of destructuring bindings and parameter patterns.

mod support;

use seal_const_eval::ConstValue;
use support::{Fixture, clean};

fn int(fixture: &Fixture, name: &str) -> u128 {
    match fixture.value(name) {
        ConstValue::Int { bits, .. } => *bits,
        other => panic!("`{name}` is not an integer: {other:?}"),
    }
}

#[test]
fn a_const_function_evaluates_a_destructuring_let() {
    let fixture = clean(
        "const func sum(pair: (i32, i32)) -> i32 { \
           let (left, right) = pair; \
           left + right \
         } \
         const RESULT: i32 = sum((20, 22));",
    );
    assert_eq!(int(&fixture, "RESULT"), 42);
}

#[test]
fn a_const_function_parameter_pattern_binds_its_fields() {
    let fixture = clean(
        "struct Point { x: i32, y: i32 } \
         const func total(Point { x, y }: Point) -> i32 { x + y } \
         const RESULT: i32 = total(Point { x: 40, y: 2 });",
    );
    assert_eq!(int(&fixture, "RESULT"), 42);
}

#[test]
fn a_const_function_let_else_selects_success_and_failure() {
    let fixture = clean(
        "enum Slot { Empty, Full(i32) } \
         const func unwrap(slot: Slot) -> i32 { \
           let Slot::Full(value) = slot else { return 0; }; \
           value \
         } \
         const PRESENT: i32 = unwrap(Slot::Full(42)); \
         const ABSENT: i32 = unwrap(Slot::Empty);",
    );
    assert_eq!(int(&fixture, "PRESENT"), 42);
    assert_eq!(int(&fixture, "ABSENT"), 0);
}

#[test]
fn a_const_function_evaluates_a_generic_parameter_pattern() {
    let fixture = clean(
        "struct Pair<T> { first: T, second: T } \
         const func first_of<T>(Pair { first, .. }: Pair<T>) -> T { first } \
         const RESULT: i32 = first_of(Pair { first: 42, second: 0 });",
    );
    assert_eq!(int(&fixture, "RESULT"), 42);
}

#[test]
fn a_const_function_evaluates_a_wildcard_let_without_moving() {
    let fixture = clean(
        "struct Pair { left: i32, right: i32 } \
         const func right_of(pair: Pair) -> i32 { \
           let _ = pair; \
           pair.right \
         } \
         const RESULT: i32 = right_of(Pair { left: 1, right: 42 });",
    );
    assert_eq!(int(&fixture, "RESULT"), 42);
}

#[test]
fn a_destructured_binding_of_a_drop_type_is_rejected_in_a_const_body() {
    let fixture = Fixture::compile(
        "struct Token { tag: i32 } \
         impl Drop for Token { func drop(self: *mut Token) {} } \
         struct Pair { left: Token, right: i32 } \
         const func compute(pair: Pair) -> i32 { \
           let Pair { left, right } = pair; \
           let _ = left; \
           right \
         } \
         const RESULT: i32 = compute(Pair { left: Token { tag: 1 }, right: 42 });",
    );
    fixture.expect_code("E4028");
}

#[test]
fn a_wildcard_let_of_a_drop_subject_is_rejected_in_a_const_body() {
    let fixture = Fixture::compile(
        "struct Token { tag: i32 } \
         impl Drop for Token { func drop(self: *mut Token) {} } \
         const func compute() -> i32 { \
           let (token, value) = (Token { tag: 1 }, 42); \
           let _ = token; \
           value \
         } \
         const RESULT: i32 = compute();",
    );
    fixture.expect_code("E4028");
}

#[test]
fn a_parameter_pattern_of_a_drop_type_is_rejected_in_a_const_body() {
    let fixture = Fixture::compile(
        "struct Token { tag: i32 } \
         impl Drop for Token { func drop(self: *mut Token) {} } \
         struct Pair { left: Token, right: i32 } \
         const func compute(Pair { left: _, right }: Pair) -> i32 { right } \
         const RESULT: i32 = compute(Pair { left: Token { tag: 1 }, right: 42 });",
    );
    fixture.expect_code("E4028");
}
