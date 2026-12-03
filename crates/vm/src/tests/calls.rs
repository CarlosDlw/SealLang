//! Calls: argument order, nesting, instantiation, and recursion.

use super::support::{Arg, Fixture, int};

#[test]
fn a_direct_call_passes_arguments_in_order() {
    let fixture = Fixture::clean(
        "func sub(a: i32, b: i32) -> i32 { a - b } \
         func run() -> i32 { sub(10, 4) }",
    );
    assert_eq!(int(&fixture.call("run", &[]).expect("called")), 6);
}

#[test]
fn a_nested_call_returns_through_each_frame() {
    let fixture = Fixture::clean(
        "func add(a: i32, b: i32) -> i32 { a + b } \
         func twice(value: i32) -> i32 { add(value, value) } \
         func run() -> i32 { add(twice(3), twice(4)) }",
    );
    assert_eq!(int(&fixture.call("run", &[]).expect("nested")), 14);
}

#[test]
fn a_generic_function_is_instantiated_per_call() {
    let fixture = Fixture::clean(
        "func identity<T>(value: T) -> T { value } \
         func run(value: i32) -> i32 { identity(value) } \
         func run_bool(value: bool) -> bool { identity(value) }",
    );
    assert_eq!(int(&fixture.call("run", &[Arg::Int(7)]).expect("i32")), 7);
    assert!(super::support::boolean(
        &fixture.call("run_bool", &[Arg::Bool(true)]).expect("bool")
    ));
}

#[test]
fn mutually_recursive_calls_terminate() {
    let fixture = Fixture::clean(
        "func even(n: i32) -> bool { if n == 0 { true } else { odd(n - 1) } } \
         func odd(n: i32) -> bool { if n == 0 { false } else { even(n - 1) } } \
         func run(n: i32) -> bool { even(n) }",
    );
    assert!(super::support::boolean(
        &fixture.call("run", &[Arg::Int(10)]).expect("even")
    ));
    assert!(!super::support::boolean(
        &fixture.call("run", &[Arg::Int(7)]).expect("odd")
    ));
}

#[test]
fn a_call_passes_every_argument_in_order() {
    let fixture = Fixture::clean(
        "func three(a: i32, b: i32, c: i32) -> i32 { a * 100 + b * 10 + c } \
         func run() -> i32 { three(1, 2, 3) }",
    );
    assert_eq!(int(&fixture.call("run", &[]).expect("ordered")), 123);
}

#[test]
fn a_call_with_no_arguments_works() {
    let fixture = Fixture::clean(
        "func answer() -> i32 { 42 } \
         func run() -> i32 { answer() }",
    );
    assert_eq!(int(&fixture.call("run", &[]).expect("called")), 42);
}

#[test]
fn a_returned_aggregate_reaches_the_caller() {
    let fixture = Fixture::clean(
        "struct Pair { left: i32, right: i32 } \
         func make(value: i32) -> Pair { Pair { left: value, right: value + 1 } } \
         func run() -> i32 { let pair = make(2); pair.left + pair.right }",
    );
    assert_eq!(int(&fixture.call("run", &[]).expect("returned")), 5);
}
