//! The chain budget: one allowance, spent by a chain and never per level.
//!
//! Each test spends a bound to its edge, so the refusal is observed at the charge
//! that crosses it and not one earlier or one later.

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
    assert_eq!(budget.expansions(), 1);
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
fn heap_is_charged_by_bytes() {
    let mut budget = ChainBudget::new(limits());
    budget.charge_heap(999).expect("under the bound");
    budget.charge_heap(1).expect("the bound itself is allowed");
    let refused = budget.charge_heap(1).expect_err("one byte too many");
    assert_eq!(refused.kind, BudgetKind::HeapBytes);
    assert_eq!(refused.limit, 1_000);
}

#[test]
fn depth_is_bounded() {
    let mut budget = ChainBudget::new(BudgetLimits {
        depth: 1,
        ..limits()
    });
    budget.enter().expect("the first invocation opens");
    assert_eq!(budget.depth(), 1);
    let refused = budget.enter().expect_err("the second one is too deep");
    assert_eq!(refused.kind, BudgetKind::Depth);
    assert_eq!(refused.limit, 1);
    budget.leave();
    assert_eq!(budget.depth(), 0);
}

#[test]
fn expansions_are_bounded_apart_from_depth() {
    let mut budget = ChainBudget::new(BudgetLimits {
        depth: 1,
        expansions: 3,
        ..limits()
    });
    for level in 0..3 {
        budget
            .enter()
            .unwrap_or_else(|_| panic!("expansion {level} fits"));
        budget.leave();
    }
    let refused = budget
        .enter()
        .expect_err("the fourth expansion does not fit");
    assert_eq!(refused.kind, BudgetKind::Expansions);
    assert_eq!(budget.expansions(), 3);
}

#[test]
fn leaving_without_entering_does_not_underflow() {
    let mut budget = ChainBudget::new(limits());
    budget.leave();
    assert_eq!(budget.depth(), 0);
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
    assert_eq!(limits.host_calls, 1_000_000);
    assert_eq!(limits.depth, 128);
}

#[test]
fn a_fresh_chain_accepts_the_declaration_budget() {
    let mut budget = ChainBudget::new(BudgetLimits::default());
    let declared = BudgetLimits {
        steps: 20_000_000,
        ..BudgetLimits::default()
    };
    assert!(budget.retune(declared));
    assert_eq!(budget.limits().steps, 20_000_000);
    budget.charge_step().expect("the first step fits");
    assert!(
        !budget.retune(BudgetLimits::default()),
        "spent work pins the allowance"
    );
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
    ];
    for kind in kinds {
        assert!(!kind.as_str().is_empty(), "{kind:?} needs a name");
    }
}
