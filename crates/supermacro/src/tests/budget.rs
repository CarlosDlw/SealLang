//! The chain budget: one allowance, spent by a chain and never per level.
//!
//! Each test spends a bound to its edge, so the refusal is observed at the charge
//! that crosses it and not one earlier or one later. Depth and the invocation
//! count belong to the chain and are tested next to it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::budget::{BudgetKind, BudgetLimits, ChainBudget, Charge};

/// A budget with every bound wide enough that a test can reach one of them.
fn limits() -> BudgetLimits {
    BudgetLimits {
        steps: 2,
        emitted_tokens: 1_000,
        host_calls: 2,
        heap_bytes: 1_000,
        depth: 2,
        expansions: 3,
    }
}

#[test]
fn a_step_is_charged_until_the_bound() {
    let mut budget = ChainBudget::new(limits());
    budget.charge_step().expect("the first step fits");
    budget.charge_step().expect("the second step fits");
    let refused = budget
        .charge_step()
        .expect_err("the third step does not fit");
    assert_eq!(refused.kind, BudgetKind::Steps);
    assert_eq!(refused.limit, 2);
    assert_eq!(budget.steps_used(), 2);
}

#[test]
fn a_refused_chain_stays_refused() {
    let mut budget = ChainBudget::new(limits());
    budget.charge_tokens(1_001).expect_err("past the bound");
    assert_eq!(budget.refused(), Some(BudgetKind::EmittedTokens));
    let refused = budget
        .charge_step()
        .expect_err("a chain that was refused does not resume");
    assert_eq!(refused.kind, BudgetKind::EmittedTokens);
    assert_eq!(budget.steps_used(), 0, "the refused charge spent nothing");
}

#[test]
fn a_replayed_cost_is_charged_like_the_run() {
    let mut budget = ChainBudget::new(limits());
    budget
        .charge_record(Charge {
            steps: 2,
            tokens: 5,
            host_calls: 1,
            expansions: 1,
        })
        .expect("the recorded cost fits");
    assert_eq!(budget.steps_used(), 2);
    assert_eq!(budget.tokens_emitted(), 5);
    assert_eq!(budget.host_calls(), 1);
    let refused = budget
        .charge_record(Charge {
            steps: 1,
            ..Charge::default()
        })
        .expect_err("the next step crosses the bound");
    assert_eq!(refused.kind, BudgetKind::Steps);
    assert_eq!(
        budget.tokens_emitted(),
        5,
        "the charges after the refusal spend nothing"
    );
}

#[test]
fn emitted_tokens_are_cumulative() {
    let mut budget = ChainBudget::new(limits());
    budget.charge_tokens(600).expect("half the bound");
    let refused = budget
        .charge_tokens(600)
        .expect_err("the second half crosses the bound");
    assert_eq!(refused.kind, BudgetKind::EmittedTokens);
    assert_eq!(
        budget.tokens_emitted(),
        1_200,
        "the charge is recorded before the refusal, so the report can name it"
    );
}

#[test]
fn host_calls_are_counted_one_by_one() {
    let mut budget = ChainBudget::new(limits());
    budget.charge_host_call().expect("first call");
    budget.charge_host_call().expect("second call");
    let refused = budget.charge_host_call().expect_err("third call");
    assert_eq!(refused.kind, BudgetKind::HostCalls);
    assert_eq!(
        budget.host_calls(),
        3,
        "the refused call is counted, so the report can name it"
    );
}

#[test]
fn the_heap_bound_is_reached_exactly() {
    let mut budget = ChainBudget::new(limits());
    budget.observe_heap(999).expect("under the bound");
    budget
        .observe_heap(1_000)
        .expect("the bound itself is allowed");
    let refused = budget.observe_heap(1_001).expect_err("one byte too many");
    assert_eq!(refused.kind, BudgetKind::HeapBytes);
    assert_eq!(refused.limit, 1_000);
    assert_eq!(budget.heap_peak(), 1_001);
}

#[test]
fn the_peak_is_the_high_water_not_the_sum() {
    let mut budget = ChainBudget::new(limits());
    budget.observe_heap(800).expect("first allocation");
    budget
        .observe_heap(100)
        .expect("a release and a smaller allocation");
    budget
        .observe_heap(900)
        .expect("still under the first peak's bound");
    assert_eq!(
        budget.heap_peak(),
        900,
        "releasing 700 bytes must not be charged as if they were still held"
    );
}

#[test]
fn an_allocation_after_a_release_stays_under_the_peak() {
    let mut budget = ChainBudget::new(BudgetLimits {
        heap_bytes: 100,
        ..limits()
    });
    budget.observe_heap(90).expect("almost the whole bound");
    budget
        .observe_heap(10)
        .expect("the release keeps the high-water mark");
    budget
        .observe_heap(95)
        .expect("a later allocation under the first peak is admitted");
    assert_eq!(budget.heap_peak(), 95);
}

#[test]
fn a_default_budget_allows_a_million_tokens() {
    let mut budget = ChainBudget::new(BudgetLimits::default());
    budget
        .charge_tokens(1_000_000)
        .expect("the design's bound is reached exactly");
    let refused = budget.charge_tokens(1).expect_err("and not exceeded");
    assert_eq!(refused.kind, BudgetKind::EmittedTokens);
}

#[test]
fn the_defaults_are_the_language_constants() {
    let limits = BudgetLimits::default();
    assert_eq!(limits.steps, BudgetLimits::DEFAULT_STEPS);
    assert_eq!(limits.steps, 10_000_000);
    assert_eq!(BudgetLimits::CEILING_STEPS, 100_000_000);
    assert_eq!(limits.emitted_tokens, 1_000_000);
    assert_eq!(limits.host_calls, 1_000_000);
    assert_eq!(limits.depth, 128);
    assert_eq!(limits.expansions, 4_096);
    assert_eq!(limits.heap_bytes, 256 * 1024 * 1024);
    assert_eq!(BudgetLimits::CEILING_HEAP_BYTES, 1024 * 1024 * 1024);
}

#[test]
fn the_declaration_constants_and_the_budget_agree() {
    // The declaration grammar and the chain budget are two crates with the same
    // language numbers. Pinning them here is what keeps an edit in one from
    // silently making the other's diagnostic wrong.
    assert_eq!(
        BudgetLimits::DEFAULT_STEPS,
        seal_attributes::DEFAULT_STEPS,
        "the default step budget"
    );
    assert_eq!(
        BudgetLimits::CEILING_STEPS,
        seal_attributes::MAX_STEPS,
        "the step ceiling"
    );
    assert_eq!(
        BudgetLimits::DEFAULT_HEAP,
        seal_attributes::DEFAULT_HEAP_BYTES,
        "the default heap budget"
    );
    assert_eq!(
        BudgetLimits::CEILING_HEAP_BYTES,
        seal_attributes::MAX_HEAP_BYTES,
        "the heap ceiling"
    );
}

#[test]
fn a_declaration_may_request_the_full_one_gib_ceiling() {
    // The declaration grammar accepts exactly the ceiling the chain enforces; a
    // rejection one byte below it would mean the two constants drifted.
    assert_eq!(
        seal_attributes::MAX_HEAP_BYTES,
        1024 * 1024 * 1024,
        "the declaration accepts one gibibyte"
    );
    assert_eq!(
        seal_attributes::MAX_HEAP_BYTES,
        BudgetLimits::CEILING_HEAP_BYTES
    );
}

#[test]
fn cancellation_refuses_the_next_step_and_host_call() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut budget = ChainBudget::new(limits());
    budget.observe_cancellation(Arc::clone(&flag));
    budget.charge_step().expect("no cancellation yet");

    flag.store(true, Ordering::Relaxed);
    let refused = budget
        .charge_step()
        .expect_err("the next step observes cancellation");
    assert_eq!(refused.kind, BudgetKind::Cancelled);
    assert_eq!(refused.limit, 0);
    assert_eq!(refused.observed, 0);
    assert_eq!(budget.steps_used(), 1, "the refused step spent nothing");
    assert_eq!(budget.refused(), Some(BudgetKind::Cancelled));

    let refused = budget
        .charge_host_call()
        .expect_err("the next host call observes cancellation");
    assert_eq!(refused.kind, BudgetKind::Cancelled);
    assert_eq!(budget.host_calls(), 0);
}

#[test]
fn cancellation_is_not_allowed_to_overwrite_an_earlier_refusal() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut budget = ChainBudget::new(limits());
    budget.observe_cancellation(Arc::clone(&flag));
    budget
        .charge_tokens(1_001)
        .expect_err("the token bound is refused first");
    flag.store(true, Ordering::Relaxed);
    let refused = budget.charge_step().expect_err("the chain stays refused");
    assert_eq!(
        refused.kind,
        BudgetKind::EmittedTokens,
        "the first refusal is the one the diagnostic names"
    );
    assert_eq!(budget.refused(), Some(BudgetKind::EmittedTokens));
}

#[test]
fn a_cancelled_replay_charge_is_not_half_applied() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut budget = ChainBudget::new(limits());
    budget.observe_cancellation(Arc::clone(&flag));
    budget
        .charge_record(Charge {
            steps: 1,
            tokens: 4,
            host_calls: 1,
            expansions: 0,
        })
        .expect("the first replay fits");
    flag.store(true, Ordering::Relaxed);
    let refused = budget
        .charge_record(Charge {
            steps: 1,
            tokens: 4,
            host_calls: 1,
            expansions: 0,
        })
        .expect_err("the cancelled replay is refused");
    assert_eq!(refused.kind, BudgetKind::Cancelled);
    assert_eq!(budget.steps_used(), 1, "no step was replayed");
    assert_eq!(budget.tokens_emitted(), 4, "no token was replayed");
    assert_eq!(budget.host_calls(), 1, "no host call was replayed");
}

#[test]
fn every_kind_has_a_name() {
    let kinds = [
        BudgetKind::Steps,
        BudgetKind::EmittedTokens,
        BudgetKind::HostCalls,
        BudgetKind::HeapBytes,
        BudgetKind::Depth,
        BudgetKind::Expansions,
        BudgetKind::Cancelled,
    ];
    for kind in kinds {
        assert!(!kind.as_str().is_empty(), "{kind:?} needs a name");
    }
    assert_eq!(BudgetKind::Cancelled.as_str(), "cancellation");
}
