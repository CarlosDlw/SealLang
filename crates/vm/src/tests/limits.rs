//! Limits: the chain's step budget, its granularity, and its reporting.
//!
//! A run does not own its step count: the chain does. Every test here talks about
//! the budget the run was given, which is why the numbers survive from one call
//! to the next.

use seal_supermacro::BudgetLimits;

use super::support::{Arg, Fixture, budget, budget_with_steps, int};
use crate::{Limits, VmError};

const LOOP: &str = "func count(n: i32) -> i32 { \
         let mut i = 0; \
         let mut total = 0; \
         while i < n { total = total + i; i = i + 1; } \
         total \
     }";

#[test]
fn the_language_budget_is_not_clamped() {
    // The VM used to clamp at 256 MiB while the language allowed 1 GiB. The arena
    // now takes exactly the value the chain granted, so a macro that asked for
    // the ceiling is not silently refused at a quarter of it.
    let ceiling = BudgetLimits::CEILING_HEAP_BYTES;
    assert_eq!(ceiling, 1024 * 1024 * 1024);
    assert_eq!(Limits::new().with_heap(ceiling).heap_bytes, ceiling);
    assert!(ceiling > Limits::DEFAULT_HEAP);
}

#[test]
fn ten_million_steps_is_e2321() {
    // The language constants are asserted rather than re-run here: exercising ten
    // million real steps is the benchmark's job, and a unit test that depended on
    // host speed would fail on a slow machine. The behavior is proven at a small
    // limit below.
    assert_eq!(BudgetLimits::DEFAULT_STEPS, 10_000_000);
    assert_eq!(BudgetLimits::CEILING_STEPS, 100_000_000);

    let fixture = Fixture::clean(LOOP);
    let error = fixture
        .call_with_budget(
            "count",
            &[Arg::Int(1_000)],
            &budget_with_steps(1_000),
            Limits::default(),
        )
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
        .call_with_budget("boom", &[], &budget_with_steps(0), Limits::default())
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
        0,
        "the refused step is never executed, so it is never charged"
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
    // One budget, two runs: the second run spends what the first did not use,
    // which is what "per chain" means when a chain runs more than one body.
    let budget = budget();
    let shallow = fixture
        .call_with_budget("descend", &[Arg::Int(1)], &budget, Limits::default())
        .expect("one call");
    let after_shallow = budget.steps_used();
    assert!(after_shallow > 0);
    let deep = fixture
        .call_with_budget("descend", &[Arg::Int(20)], &budget, Limits::default())
        .expect("many calls");
    assert!(
        budget.steps_used() > after_shallow * 5,
        "every frame draws from the same budget: {} then {}",
        after_shallow,
        budget.steps_used()
    );
    assert_eq!(
        deep.budget.used_steps(),
        budget.steps_used(),
        "the run reports the chain's counter, not a private copy"
    );
    assert!(shallow.budget.used_steps() < deep.budget.used_steps());
}

#[test]
fn the_step_limit_is_reported_with_its_count() {
    let fixture = Fixture::clean(LOOP);
    let error = fixture
        .call_with_budget(
            "count",
            &[Arg::Int(100)],
            &budget_with_steps(10),
            Limits::default(),
        )
        .expect_err("ten steps is not enough");
    let VmError::StepLimit { used, limit, .. } = error else {
        panic!("expected a step limit, found {error:?}");
    };
    assert_eq!(limit, 10);
    assert_eq!(
        used, 10,
        "the charge that crosses the bound spends nothing, so the report names the bound"
    );
}

#[test]
fn a_refused_budget_refuses_the_next_run() {
    let fixture = Fixture::clean("func one() -> i32 { 1 }");
    let budget = budget_with_steps(0);
    fixture
        .call_with_budget("one", &[], &budget, Limits::default())
        .expect_err("no step is allowed");
    let error = fixture
        .call_with_budget("one", &[], &budget, Limits::default())
        .expect_err("the chain stays refused");
    assert_eq!(error.code().code(), "E2321");
    assert_eq!(
        error
            .budget()
            .expect("the refusal names the exhausted budget")
            .step_limit(),
        0
    );
}
