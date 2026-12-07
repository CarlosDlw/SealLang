//! The expansion chain: one identity, one stack, two limits.
//!
//! The tests reach each bound exactly, keep the guards they open, and check that
//! a refusal does not leave a frame behind.

use seal_def::DefId;
use seal_hash::{Fingerprint, stable_hash_of};
use seal_index::Idx;

use crate::budget::{BudgetKind, BudgetLimits};
use crate::chain::{ChainEnterError, ChainHandle};

/// A definition index that only needs to be distinct from the others.
fn definition(index: usize) -> DefId {
    DefId::from_usize(index)
}

/// A distinct argument fingerprint for a recursion that consumes its input.
fn arguments(value: u64) -> Fingerprint {
    stable_hash_of(&value)
}

/// Limits wide enough that a test can build the stack it needs.
fn limits() -> BudgetLimits {
    BudgetLimits::default()
}

#[test]
fn a_top_level_call_opens_one_chain() {
    let chain = ChainHandle::new(limits());
    let frame = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("the top-level invocation fits");
    assert_eq!(chain.depth(), 1);
    assert_eq!(chain.expansions(), 1);
    drop(frame);
    assert_eq!(chain.depth(), 0);
    assert_eq!(chain.expansions(), 1, "leaving does not un-count the work");
}

#[test]
fn a_nested_call_shares_the_chain() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let _inner = chain
        .enter(definition(1), "inner", Fingerprint::ZERO)
        .expect("inner");
    assert_eq!(chain.expansions(), 2, "both frames charged the same chain");
    assert_eq!(chain.depth(), 2);
}

#[test]
fn the_path_names_every_macro_outermost_first() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let _middle = chain
        .enter(definition(1), "middle", Fingerprint::ZERO)
        .expect("middle");
    let _inner = chain
        .enter(definition(2), "inner", Fingerprint::ZERO)
        .expect("inner");
    let path = chain.path();
    assert_eq!(path.to_string(), "outer -> middle -> inner");
    let names: Vec<&str> = path.names().collect();
    assert_eq!(names, ["outer", "middle", "inner"]);
}

#[test]
fn a_sibling_call_is_a_separate_frame() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    {
        let _first = chain
            .enter(definition(1), "first", Fingerprint::ZERO)
            .expect("first");
    }
    let _second = chain
        .enter(definition(2), "second", Fingerprint::ZERO)
        .expect("second");
    assert_eq!(chain.path().to_string(), "outer -> second");
    assert_eq!(chain.depth(), 2);
    assert_eq!(chain.expansions(), 3);
}

#[test]
fn leaving_restores_the_parent_depth() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let inner = chain
        .enter(definition(1), "inner", Fingerprint::ZERO)
        .expect("inner");
    assert_eq!(chain.depth(), 2);
    drop(inner);
    assert_eq!(chain.depth(), 1);
    assert_eq!(chain.path().to_string(), "outer");
}

#[test]
fn a_refused_frame_is_not_pushed() {
    let chain = ChainHandle::new(BudgetLimits {
        depth: 1,
        ..limits()
    });
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let refused = chain
        .enter(definition(1), "inner", Fingerprint::ZERO)
        .expect_err("the second frame is too deep");
    assert!(matches!(
        refused,
        ChainEnterError::Budget(ref exhausted) if exhausted.kind == BudgetKind::Depth
    ));
    assert_eq!(chain.depth(), 1, "the refused frame was never pushed");
    assert_eq!(chain.path().to_string(), "outer");
    assert_eq!(chain.expansions(), 1);
}

#[test]
fn an_error_unwinds_every_frame() {
    let chain = ChainHandle::new(limits());
    let result: Result<(), &'static str> = (|| {
        let _outer = chain
            .enter(definition(0), "outer", Fingerprint::ZERO)
            .map_err(|_| "outer")?;
        let _inner = chain
            .enter(definition(1), "inner", Fingerprint::ZERO)
            .map_err(|_| "inner")?;
        Err("the run failed")
    })();
    assert!(result.is_err());
    assert_eq!(chain.depth(), 0, "both guards released their frames");
}

#[test]
fn a_sibling_definition_with_the_same_input_is_not_a_cycle() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let _same_input = chain
        .enter(definition(1), "other", Fingerprint::ZERO)
        .expect("a different definition is not a repeat");
    assert_eq!(chain.depth(), 2);
}

#[test]
fn a_repeated_frame_with_the_same_input_is_a_cycle() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "loop", Fingerprint::ZERO)
        .expect("outer");
    let refused = chain
        .enter(definition(0), "loop", Fingerprint::ZERO)
        .expect_err("the same call cannot make progress");
    let ChainEnterError::Cycle(path) = refused else {
        panic!("a repeated frame is a cycle, not a limit");
    };
    assert_eq!(path.to_string(), "loop -> loop");
    assert_eq!(chain.depth(), 1, "the refused frame was not pushed");
    assert_eq!(chain.expansions(), 1);
}

#[test]
fn a_recursive_call_with_new_input_is_a_frame() {
    let chain = ChainHandle::new(limits());
    let _outer = chain
        .enter(definition(0), "count", arguments(2))
        .expect("outer");
    let _inner = chain
        .enter(definition(0), "count", arguments(1))
        .expect("smaller input is a normal recursion");
    assert_eq!(chain.path().to_string(), "count -> count");
}

#[test]
fn a_second_root_opens_a_second_chain() {
    let first = ChainHandle::new(limits());
    let second = ChainHandle::new(limits());
    assert_ne!(first.id(), second.id());
    let _first_root = first
        .enter(definition(0), "first", Fingerprint::ZERO)
        .expect("first root");
    let _second_root = second
        .enter(definition(0), "second", Fingerprint::ZERO)
        .expect("second root");
    assert_eq!(first.expansions(), 1);
    assert_eq!(second.expansions(), 1);
}

#[test]
fn a_chain_id_is_not_reused() {
    let first = ChainHandle::new(limits());
    let second = ChainHandle::new(limits());
    assert!(
        second.id().get() > first.id().get(),
        "the counter only moves forward: {} then {}",
        first.id(),
        second.id()
    );
}

#[test]
fn the_depth_limit_is_one_hundred_twenty_eight() {
    assert_eq!(BudgetLimits::default().depth, 128);
    let chain = ChainHandle::new(limits());
    let mut open = Vec::new();
    for level in 0..128 {
        open.push(
            chain
                .enter(definition(level), &format!("m{level}"), Fingerprint::ZERO)
                .unwrap_or_else(|_| panic!("frame {level} fits")),
        );
    }
    assert_eq!(chain.depth(), 128, "the bound itself is allowed");
}

#[test]
fn one_hundred_twenty_nine_open_invocations_are_e2326() {
    // The driver maps this refusal to E2326; the chain reports which bound ran
    // out so the diagnostic can name the depth.
    let chain = ChainHandle::new(limits());
    let mut open = Vec::new();
    for level in 0..128 {
        open.push(
            chain
                .enter(definition(level), &format!("m{level}"), Fingerprint::ZERO)
                .expect("the first 128 frames fit"),
        );
    }
    let refused = chain
        .enter(definition(128), "too-deep", Fingerprint::ZERO)
        .expect_err("the 129th open invocation is too deep");
    let ChainEnterError::Budget(exhausted) = refused else {
        panic!("the depth bound is a budget refusal");
    };
    assert_eq!(exhausted.kind, BudgetKind::Depth);
    assert_eq!(exhausted.limit, 128);
    assert_eq!(chain.depth(), 128);
}

#[test]
fn the_top_level_invocation_counts_as_one() {
    let chain = ChainHandle::new(BudgetLimits {
        expansions: 1,
        ..limits()
    });
    let frame = chain
        .enter(definition(0), "only", Fingerprint::ZERO)
        .expect("the top-level call is the first invocation");
    assert_eq!(chain.expansions(), 1);
    drop(frame);
    let refused = chain
        .enter(definition(1), "next", Fingerprint::ZERO)
        .expect_err("the chain has no room for a second invocation");
    assert!(matches!(
        refused,
        ChainEnterError::Budget(ref exhausted)
            if exhausted.kind == BudgetKind::Expansions && exhausted.limit == 1
    ));
}

#[test]
fn four_thousand_ninety_six_expansions_are_allowed() {
    assert_eq!(BudgetLimits::default().expansions, 4_096);
    let chain = ChainHandle::new(BudgetLimits {
        depth: 1,
        expansions: 4_096,
        ..limits()
    });
    for index in 0..4_096 {
        let frame = chain
            .enter(definition(index % 4), "wide", Fingerprint::ZERO)
            .unwrap_or_else(|_| panic!("invocation {index} fits"));
        drop(frame);
    }
    assert_eq!(chain.expansions(), 4_096, "the bound itself is allowed");
}

#[test]
fn four_thousand_ninety_seven_expansions_are_e2326() {
    let chain = ChainHandle::new(BudgetLimits {
        depth: 1,
        expansions: 4_096,
        ..limits()
    });
    for _ in 0..4_096 {
        drop(
            chain
                .enter(definition(0), "wide", Fingerprint::ZERO)
                .expect("within the bound"),
        );
    }
    let refused = chain
        .enter(definition(0), "wider", Fingerprint::ZERO)
        .expect_err("one more invocation crosses the bound");
    let ChainEnterError::Budget(exhausted) = refused else {
        panic!("the count bound is a budget refusal");
    };
    assert_eq!(exhausted.kind, BudgetKind::Expansions);
    assert_eq!(exhausted.limit, 4_096);
}

#[test]
fn the_count_and_the_depth_are_shared_by_nested_calls() {
    let chain = ChainHandle::new(BudgetLimits {
        depth: 2,
        expansions: 2,
        ..limits()
    });
    let _outer = chain
        .enter(definition(0), "outer", Fingerprint::ZERO)
        .expect("outer");
    let _inner = chain
        .enter(definition(1), "inner", Fingerprint::ZERO)
        .expect("inner shares the count");
    let refused = chain
        .enter(definition(2), "next", Fingerprint::ZERO)
        .expect_err("a third invocation exceeds both the count and the depth");
    assert!(matches!(
        refused,
        ChainEnterError::Budget(ref exhausted) if exhausted.kind == BudgetKind::Depth
    ));
}

#[test]
fn a_hit_charges_every_nested_invocation_once() {
    let chain = ChainHandle::new(BudgetLimits {
        expansions: 4,
        ..limits()
    });
    let frame = chain
        .enter(definition(0), "hit", Fingerprint::ZERO)
        .expect("the invocation that observed the hit");
    // The recorded run entered three more invocations; the caller subtracts the
    // one already counted by the frame.
    chain.charge_expansions(3).expect("the nested count fits");
    assert_eq!(chain.expansions(), 4);
    let refused = chain
        .charge_expansions(1)
        .expect_err("the fifth invocation crosses the bound");
    assert_eq!(refused.kind, BudgetKind::Expansions);
    drop(frame);
}

#[test]
fn an_empty_chain_names_no_frame() {
    let chain = ChainHandle::new(limits());
    assert!(chain.path().is_empty());
    assert_eq!(chain.path().to_string(), "");
    assert_eq!(chain.depth(), 0);
    assert_eq!(chain.expansions(), 0);
}
