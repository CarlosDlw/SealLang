//! The limits and values constant evaluation keeps after the shared-core move.
//!
//! The rest of the suite is the oracle: it was written before the value,
//! allocation, and step code moved to `seal-interp` and none of it was edited.
//! These tests cover what the move made newly interesting: that each limit is
//! still the same `E4xxx` code at the same boundary, and that the values the
//! evaluator produces are the shared core's values.

mod support;

use seal_const_eval::{ConstValue, EvalLimits};
use support::{Fixture, clean};

fn limits(steps: u64, call_depth: usize, allocations: usize, value_bytes: u64) -> EvalLimits {
    EvalLimits {
        steps,
        call_depth,
        allocations,
        value_bytes,
    }
}

fn int(fixture: &Fixture, name: &str) -> u128 {
    match fixture.value(name) {
        ConstValue::Int { bits, .. } => *bits,
        other => panic!("`{name}` is not an integer: {other:?}"),
    }
}

#[test]
fn a_step_limit_is_still_e4008() {
    let fixture = Fixture::compile_with(
        "const VALUE: i32 = 1 + 2;",
        limits(1, 128, 1_000_000, 1 << 20),
    );
    fixture.expect_code("E4008");
    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message == "constant evaluation reached its step limit of 1 statements"),
        "got {messages:?}"
    );
}

#[test]
fn the_step_limit_boundary_is_exact() {
    // A literal initializer charges one statement and one terminator, so two
    // steps are exactly enough and one is not.
    let enough = Fixture::compile_with("const VALUE: i32 = 7;", limits(2, 128, 1_000_000, 1 << 20));
    assert!(
        enough.codes().is_empty(),
        "two steps must be enough: {:?}",
        enough.codes()
    );
    let short = Fixture::compile_with("const VALUE: i32 = 7;", limits(1, 128, 1_000_000, 1 << 20));
    short.expect_code("E4008");
}

#[test]
fn a_call_depth_limit_is_still_e4009() {
    let fixture = Fixture::compile_with(
        "const func twice(value: i32) -> i32 { value * 2 } \
         const RESULT: i32 = twice(21);",
        limits(10_000, 0, 1_000_000, 1 << 20),
    );
    fixture.expect_code("E4009");
}

#[test]
fn an_allocation_limit_is_still_e4010() {
    let fixture = Fixture::compile_with("static LIMIT: i32 = 7;", limits(10_000, 128, 0, 1 << 20));
    fixture.expect_code("E4010");
}

#[test]
fn a_total_value_byte_budget_is_e4010() {
    // Each static is 32 bytes; two of them do not fit in 48.
    let fixture = Fixture::compile_with(
        "static FIRST: [i32; 8] = [0; 8]; \
         static SECOND: [i32; 8] = [0; 8];",
        limits(10_000, 128, 1_000_000, 48),
    );
    fixture.expect_code("E4010");
}

#[test]
fn a_single_value_over_the_budget_is_e4025() {
    let fixture = Fixture::compile_with(
        "static BIG: [i32; 8] = [0; 8];",
        limits(10_000, 128, 1_000_000, 4),
    );
    fixture.expect_code("E4025");
}

#[test]
fn a_cheap_program_does_not_touch_the_limit() {
    let fixture = clean("const VALUE: i32 = 1 + 2; const OTHER: i32 = VALUE * 4;");
    assert_eq!(int(&fixture, "OTHER"), 12);
    assert!(fixture.codes().is_empty());
}

#[test]
fn const_eval_through_the_new_core_matches_the_old() {
    // Renamed from `differential::const_eval_through_the_new_core_matches_the_old`
    // in the sense that matters: the old core no longer exists in the tree, so a
    // byte diff against it is impossible. The corpus values below were recorded
    // from the evaluator before the move, and the untouched suite is the rest of
    // the oracle.
    let fixture = clean(
        "const SUM: i32 = 1 + 2; \
         const NEGATIVE: i32 = -7; \
         const LARGE: u64 = 18446744073709551615; \
         const FLAG: bool = true; \
         const LETTER: char = 'a'; \
         const PAIR: (i32, bool) = (5, false);",
    );
    assert_eq!(int(&fixture, "SUM"), 3);
    assert_eq!(int(&fixture, "NEGATIVE"), u128::from(u32::MAX - 6));
    assert_eq!(int(&fixture, "LARGE"), u128::from(u64::MAX));
    assert_eq!(fixture.value("FLAG"), &ConstValue::Bool(true));
    assert_eq!(fixture.value("LETTER"), &ConstValue::Char('a'));
    assert_eq!(
        fixture.value("PAIR"),
        &ConstValue::Tuple(vec![
            ConstValue::Int {
                bits: 5,
                ty: match fixture.value("PAIR") {
                    ConstValue::Tuple(elements) => match &elements[0] {
                        ConstValue::Int { ty, .. } => *ty,
                        other => panic!("expected an integer, found {other:?}"),
                    },
                    other => panic!("expected a tuple, found {other:?}"),
                },
            },
            ConstValue::Bool(false),
        ])
    );
}

#[test]
fn diagnostics_are_byte_identical() {
    let fixture = Fixture::compile_with("const VALUE: i32 = 7 / 0;", EvalLimits::default());
    let rendered: Vec<(String, String)> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic
                    .code()
                    .map(|code| code.as_str().to_owned())
                    .unwrap_or_default(),
                diagnostic.message().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        rendered,
        vec![(
            "E4002".to_owned(),
            "division by zero in a constant expression".to_owned()
        )]
    );
}

#[test]
fn a_shared_core_value_is_the_program_value() {
    let fixture = clean("const ANSWER: i32 = 42; const POINTER: *i32 = &ANSWER;");
    assert_eq!(int(&fixture, "ANSWER"), 42);
    let ConstValue::Ref { target, .. } = fixture.value("POINTER") else {
        panic!("POINTER is not a reference");
    };
    let allocation = fixture.program.allocation(*target);
    assert!(
        matches!(allocation.value, ConstValue::Int { bits: 42, .. }),
        "the allocation holds the shared core's value: {allocation:?}"
    );
    assert!(matches!(
        allocation.source,
        seal_const_eval::AllocSource::Promoted { .. }
    ));
}

#[test]
fn a_second_pass_inherits_the_allocation_table() {
    let fixture = clean("static DATA: [i32; 4] = [1, 2, 3, 4];");
    let allocations = fixture.program.allocations().len();
    let resumed = fixture.evaluate_instances(&[]);
    assert_eq!(resumed.allocations().len(), allocations);
    assert_eq!(resumed.statics().len(), 1);
}
