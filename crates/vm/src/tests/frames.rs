//! Frames: arguments, locals, returns, recursion, and the depth bound.

use super::support::{Arg, Fixture, int};
use crate::Limits;

#[test]
fn a_return_value_reaches_the_caller() {
    let fixture = Fixture::clean("func add(a: i32, b: i32) -> i32 { a + b }");
    let value = fixture
        .call("add", &[Arg::Int(2), Arg::Int(3)])
        .expect("the call returns");
    assert_eq!(int(&value), 5);
}

#[test]
fn locals_do_not_leak_between_calls() {
    let fixture = Fixture::clean(
        "func accumulate(seed: i32) -> i32 { \
             let first = seed; \
             let second = first + 1; \
             first + second \
         }",
    );
    assert_eq!(
        int(&fixture.call("accumulate", &[Arg::Int(1)]).expect("first")),
        3
    );
    assert_eq!(
        int(&fixture.call("accumulate", &[Arg::Int(10)]).expect("second")),
        21
    );
}

#[test]
fn a_recursive_call_gets_its_own_locals() {
    let fixture = Fixture::clean(
        "func factorial(n: i32) -> i32 { \
             if n <= 1 { 1 } else { n * factorial(n - 1) } \
         }",
    );
    assert_eq!(
        int(&fixture.call("factorial", &[Arg::Int(5)]).expect("5!")),
        120
    );
}

#[test]
fn the_frame_stack_is_bounded_at_128() {
    let fixture = Fixture::clean(
        "func descend(n: i32) -> i32 { \
             if n == 0 { 0 } else { descend(n - 1) } \
         }",
    );
    let error = fixture.expect_code("descend", &[Arg::Int(500)], "E2323");
    assert!(
        matches!(error, crate::VmError::DepthLimit { limit: 128, .. }),
        "the limit is the language's: {error:?}"
    );
    assert_eq!(
        int(&fixture
            .call("descend", &[Arg::Int(100)])
            .expect("within depth")),
        0
    );
}

#[test]
fn the_depth_limit_is_e2323() {
    let fixture = Fixture::clean("func descend(n: i32) -> i32 { descend(n) }");
    let error = fixture.expect_code("descend", &[Arg::Int(1)], "E2323");
    assert_eq!(
        error.backtrace().len(),
        Limits::CALL_DEPTH,
        "every active frame is reported"
    );
}

#[test]
fn an_argument_is_copied_not_aliased() {
    let fixture = Fixture::clean(
        "func bump(v: i32) -> i32 { \
             let w = v + 1; \
             w \
         }",
    );
    let first = fixture.call("bump", &[Arg::Int(1)]).expect("first");
    let second = fixture.call("bump", &[Arg::Int(1)]).expect("second");
    assert_eq!(int(&first), 2);
    assert_eq!(
        int(&second),
        2,
        "the argument is a value, not shared storage"
    );
}
