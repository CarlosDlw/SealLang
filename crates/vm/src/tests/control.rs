//! Control flow: branches, loops, match, returns, and the fault cases.

use seal_def::DefKind;
use seal_mir::{BasicBlockId, TerminatorKind};

use super::support::{Arg, Fixture, boolean, int};
use crate::VmError;

#[test]
fn if_else_takes_the_checked_branch() {
    let fixture = Fixture::clean("func pick(flag: bool) -> i32 { if flag { 1 } else { 2 } }");
    assert_eq!(
        int(&fixture.call("pick", &[Arg::Bool(true)]).expect("true")),
        1
    );
    assert_eq!(
        int(&fixture.call("pick", &[Arg::Bool(false)]).expect("false")),
        2
    );
}

#[test]
fn a_loop_counts_down_to_zero() {
    let fixture = Fixture::clean(
        "func sum(n: i32) -> i32 { \
             let mut i = n; \
             let mut total = 0; \
             while i > 0 { total = total + i; i = i - 1; } \
             total \
         }",
    );
    assert_eq!(int(&fixture.call("sum", &[Arg::Int(4)]).expect("sum")), 10);
    assert_eq!(int(&fixture.call("sum", &[Arg::Int(0)]).expect("zero")), 0);
}

#[test]
fn a_match_switch_selects_one_arm() {
    let fixture = Fixture::clean(
        "enum Command { Stop, Move(i32) } \
         func classify(command: Command) -> i32 { \
             match command { \
                 Command::Stop => 0, \
                 Command::Move(step) => step + 1, \
             } \
         } \
         func stopped() -> i32 { classify(Command::Stop) } \
         func moved() -> i32 { classify(Command::Move(41)) }",
    );
    assert_eq!(int(&fixture.call("stopped", &[]).expect("stop")), 0);
    assert_eq!(int(&fixture.call("moved", &[]).expect("move")), 42);
}

#[test]
fn an_unreachable_terminator_is_a_fault() {
    let fixture = Fixture::compile_edited("func target() -> i32 { 1 }", |hir, mir| {
        let def = first_function(hir);
        for body in mir.bodies.iter_mut() {
            if body.owner == def {
                let entry = body.entry;
                let block = &mut body.blocks[entry];
                block.statements.clear();
                block.terminator.kind = TerminatorKind::Unreachable;
            }
        }
    });
    let error = fixture.expect_error("target", &[]);
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: crate::FaultKind::Unreachable,
                ..
            }
        ),
        "got {error:?}"
    );
    assert_eq!(error.code().code(), "E2329");
}

#[test]
fn a_bounds_check_panic_reports_from_the_callee() {
    // Rewritten from `an_assert_failure_returns_to_the_caller`: this MIR has no
    // `Assert` terminator. An assertion is a branch to a `Panic` block, so the
    // test drives the path that exists — a check failing in a callee whose caller
    // appears in the backtrace.
    let fixture = Fixture::clean(
        "func at(values: [i32; 3], index: usize) -> i32 { values[index] } \
         func caller() -> i32 { at([1, 2, 3], 5) }",
    );
    let error = fixture.expect_code("caller", &[], "E2320");
    let VmError::Panic(report) = &error else {
        panic!("expected a panic, found {error:?}");
    };
    assert!(
        report.message.contains("index") || report.message.contains("bounds"),
        "the message names the check: {}",
        report.message
    );
    assert_eq!(error.backtrace().len(), 2, "the callee and its caller");
}

#[test]
fn a_return_inside_a_loop_exits_the_function() {
    let fixture = Fixture::clean(
        "func find(n: i32) -> i32 { \
             let mut i = 0; \
             while i < 100 { \
                 if i == n { return i; } \
                 i = i + 1; \
             } \
             0 - 1 \
         }",
    );
    assert_eq!(
        int(&fixture.call("find", &[Arg::Int(3)]).expect("found")),
        3
    );
    assert_eq!(
        int(&fixture.call("find", &[Arg::Int(200)]).expect("absent")),
        u128::from(u32::MAX), // `-1` as an `i32`, in two's complement
    );
}

#[test]
fn a_terminator_targeting_a_missing_block_is_rejected_at_validation() {
    let fixture = Fixture::compile_edited("func target() -> i32 { 1 }", |hir, mir| {
        let def = first_function(hir);
        for body in mir.bodies.iter_mut() {
            if body.owner == def {
                let entry = body.entry;
                body.blocks[entry].terminator.kind =
                    TerminatorKind::Goto(BasicBlockId::from_u32(99).expect("representable"));
            }
        }
    });
    let body = fixture
        .mir
        .body_of(fixture.definition("target"))
        .expect("a body");
    assert!(
        body.validate().is_err(),
        "validation refuses a dangling edge before the VM sees it"
    );
    let error = fixture.expect_error("target", &[]);
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: crate::FaultKind::MissingBlock { block: 99 },
                ..
            }
        ),
        "got {error:?}"
    );
}

#[test]
fn a_switch_int_without_a_match_takes_the_default() {
    let fixture = Fixture::clean(
        "func label(value: i32) -> i32 { match value { 0 => 10, 1 => 11, _ => 12 } }",
    );
    assert_eq!(
        int(&fixture.call("label", &[Arg::Int(0)]).expect("zero")),
        10
    );
    assert_eq!(
        int(&fixture.call("label", &[Arg::Int(1)]).expect("one")),
        11
    );
    assert_eq!(
        int(&fixture.call("label", &[Arg::Int(9)]).expect("default")),
        12
    );
}

#[test]
fn a_boolean_and_short_circuits() {
    let fixture = Fixture::clean("func both(left: bool, right: bool) -> bool { left && right }");
    assert!(boolean(
        &fixture
            .call("both", &[Arg::Bool(true), Arg::Bool(true)])
            .expect("true")
    ));
    assert!(!boolean(
        &fixture
            .call("both", &[Arg::Bool(false), Arg::Bool(true)])
            .expect("false")
    ));
}

fn first_function(hir: &seal_hir::Hir) -> seal_def::DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function)
        .map(|(def, _)| def)
        .expect("a function")
}
