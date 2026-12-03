//! Limits: the step budget, its granularity, and its reporting.

use super::support::{Arg, Fixture, int};
use crate::{Limits, VmError};

const LOOP: &str = "func count(n: i32) -> i32 { \
         let mut i = 0; \
         let mut total = 0; \
         while i < n { total = total + i; i = i + 1; } \
         total \
     }";

#[test]
fn ten_million_steps_is_e2321() {
    // The language constant is asserted rather than re-run here: exercising ten
    // million real steps is the benchmark's job, and a unit test that depended on
    // host speed would fail on a slow machine. The behavior is proven at a small
    // limit below.
    assert_eq!(Limits::default().steps, 10_000_000);
    assert_eq!(Limits::CEILING_STEPS, 100_000_000);
    assert_eq!(Limits::new(u64::MAX).steps, Limits::CEILING_STEPS);

    let fixture = Fixture::clean(LOOP);
    let error = fixture
        .call_with("count", &[Arg::Int(1_000)], Limits::new(1_000))
        .expect_err("the budget runs out");
    assert_eq!(error.code().code(), "E2321");
    assert!(
        matches!(error, VmError::StepLimit { .. }),
        "the error names the budget: {error:?}"
    );
}

#[test]
fn the_limit_is_checked_before_the_step() {
    let fixture = Fixture::clean("func boom() -> i32 { panic(\"never reached\") }");
    let error = fixture
        .call_with("boom", &[], Limits::new(0))
        .expect_err("no step is allowed");
    assert_eq!(
        error.code().code(),
        "E2321",
        "the counter refuses before the body runs, so the panic never fires"
    );
    assert_eq!(
        error
            .budget()
            .expect("the limit reports its budget")
            .used_steps(),
        1,
        "the refused step is the one that would have run"
    );
}

#[test]
fn a_cheap_program_does_not_touch_the_limit() {
    let fixture = Fixture::clean(LOOP);
    let outcome = fixture
        .call_with("count", &[Arg::Int(3)], Limits::default())
        .expect("within the budget");
    assert_eq!(int(&outcome.value), 3);
    let budget = outcome.budget;
    assert!(budget.used_steps() > 0);
    assert!(budget.used_steps() < 20, "a three-iteration loop is cheap");
    assert_eq!(
        budget.remaining_steps(),
        budget.step_limit() - budget.used_steps()
    );
    assert_eq!(budget.call_depth(), Limits::CALL_DEPTH);
}

#[test]
fn the_counter_is_per_chain_not_per_frame() {
    let fixture = Fixture::clean(
        "func descend(n: i32) -> i32 { \
             if n == 0 { 0 } else { descend(n - 1) + 1 } \
         }",
    );
    let shallow = fixture
        .call_with("descend", &[Arg::Int(1)], Limits::default())
        .expect("one call");
    let deep = fixture
        .call_with("descend", &[Arg::Int(20)], Limits::default())
        .expect("many calls");
    assert!(
        deep.budget.used_steps() > shallow.budget.used_steps() * 5,
        "every frame draws from the same budget: {} vs {}",
        deep.budget.used_steps(),
        shallow.budget.used_steps()
    );
    assert_eq!(deep.budget.step_limit(), Limits::default().steps);
}

#[test]
fn the_step_limit_is_reported_with_its_count() {
    let fixture = Fixture::clean(LOOP);
    let error = fixture
        .call_with("count", &[Arg::Int(100)], Limits::new(10))
        .expect_err("ten steps is not enough");
    let VmError::StepLimit { used, limit, .. } = error else {
        panic!("expected a step limit, found {error:?}");
    };
    assert_eq!(limit, 10);
    assert_eq!(used, 11, "the refused step is counted");
}
