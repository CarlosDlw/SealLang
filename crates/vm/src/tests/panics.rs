//! Panics: the message, the frames, and the absence of unwinding.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::support::{Arg, Fixture, int, panic_message};

#[test]
fn an_explicit_panic_is_e2320() {
    let fixture = Fixture::clean("func boom() -> i32 { panic(\"boom\") }");
    let error = fixture.expect_code("boom", &[], "E2320");
    assert_eq!(panic_message(&error), "boom");
    assert!(
        error.to_string().contains("the macro panicked"),
        "the diagnostic says whose panic it is: {error}"
    );
}

#[test]
fn the_backtrace_lists_every_frame() {
    let fixture = Fixture::clean(
        "func boom() -> i32 { panic(\"boom\") } \
         func middle() -> i32 { boom() } \
         func outer() -> i32 { middle() }",
    );
    let error = fixture.expect_error("outer", &[]);
    assert_eq!(error.backtrace().len(), 3);
    let rendered = error.backtrace().render();
    assert_eq!(rendered.len(), 3);
    assert!(rendered.iter().all(|line| line.contains("at ")));
}

#[test]
fn the_backtrace_is_outermost_last() {
    let fixture = Fixture::clean(
        "func boom() -> i32 { panic(\"boom\") } \
         func outer() -> i32 { boom() }",
    );
    let error = fixture.expect_error("outer", &[]);
    let frames = error.backtrace().frames();
    assert_eq!(
        frames.first().expect("innermost").def,
        fixture.definition("boom")
    );
    assert_eq!(
        frames.last().expect("outermost").def,
        fixture.definition("outer")
    );
}

#[test]
fn a_panic_in_a_nested_call_keeps_both_spans() {
    let fixture = Fixture::clean(
        "func boom(value: i32) -> i32 { panic(\"boom\") } \
         func outer() -> i32 { boom(1) }",
    );
    let error = fixture.expect_error("outer", &[]);
    let frames = error.backtrace().frames();
    assert_ne!(
        frames[0].span, frames[1].span,
        "the panic span and the call span are distinct"
    );
    assert_eq!(frames[1].call_span, None, "the entry frame has no call");
    assert!(frames[0].call_span.is_some(), "the callee names its call");
}

#[test]
fn the_vm_does_not_unwind() {
    let fixture = Fixture::clean(
        "func boom() -> i32 { panic(\"boom\") } \
         func fine(value: i32) -> i32 { value + 1 }",
    );
    let def = fixture.definition("boom");
    let result = catch_unwind(AssertUnwindSafe(|| fixture.vm().run(def, &[])));
    let outcome = result.expect("no panic escapes the interpreter");
    assert!(outcome.is_err(), "the panic becomes an error value");
    // A failed run leaves nothing behind: the next one starts from scratch.
    assert_eq!(
        int(&fixture.call("fine", &[Arg::Int(41)]).expect("a clean run")),
        42
    );
}

#[test]
fn a_panic_message_is_the_value_of_its_operand() {
    let fixture = Fixture::clean(
        "func boom() -> i32 { \
             let message = \"from a local\"; \
             panic(message) \
         }",
    );
    let error = fixture.expect_code("boom", &[], "E2320");
    assert_eq!(panic_message(&error), "from a local");
}
