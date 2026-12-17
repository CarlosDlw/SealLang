//! MIR lowering tests for pattern expansion and guard failure routing.

use super::support::{assignments, function, local_named, lower_clean};
use crate::operand::{Constant, Operand};
use crate::rvalue::{BinOp, Rvalue};
use crate::terminator::TerminatorKind;

fn binding_assignment_count(body: &crate::body::Body, binding: crate::id::LocalId) -> usize {
    assignments(body)
        .into_iter()
        .filter(|(place, _)| place.local_id() == Some(binding))
        .count()
}

fn compared_int_constants(body: &crate::body::Body) -> Vec<u128> {
    assignments(body)
        .into_iter()
        .filter_map(|(_, rvalue)| match rvalue {
            Rvalue::Binary {
                op: BinOp::Eq,
                rhs: Operand::Constant(Constant::Int { value, .. }),
                ..
            } => Some(*value),
            _ => None,
        })
        .collect()
}

#[test]
fn an_at_binding_over_an_or_pattern_binds_every_alternative() {
    let (fixture, hir, mir) = lower_clean(
        "func classify(value: i32) -> i32 { \
           match value { n @ (1 | 2) => n + 40, _ => 0 } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "classify");
    let binding = local_named(&fixture, body, "n");
    assert_eq!(
        binding_assignment_count(body, binding),
        2,
        "the binding is assigned once for each alternative"
    );
    let constants = compared_int_constants(body);
    assert!(
        constants.contains(&1),
        "alternative 1 is tested: {constants:?}"
    );
    assert!(
        constants.contains(&2),
        "alternative 2 is tested: {constants:?}"
    );
}

#[test]
fn nested_at_bindings_over_or_patterns_expand_together() {
    let (fixture, hir, mir) = lower_clean(
        "func pick(pair: (i32, i32)) -> i32 { \
           match pair { whole @ (n @ (1 | 2), y) => whole.0 + n + y, _ => 0 } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "pick");
    let whole = local_named(&fixture, body, "whole");
    let n = local_named(&fixture, body, "n");
    let y = local_named(&fixture, body, "y");
    assert_eq!(binding_assignment_count(body, whole), 2);
    assert_eq!(binding_assignment_count(body, n), 2);
    assert_eq!(binding_assignment_count(body, y), 2);
    let constants = compared_int_constants(body);
    assert!(
        constants.contains(&1),
        "inner alternative 1 is tested: {constants:?}"
    );
    assert!(
        constants.contains(&2),
        "inner alternative 2 is tested: {constants:?}"
    );
}

#[test]
fn an_at_binding_in_a_variant_field_expands_its_or_pattern() {
    let (fixture, hir, mir) = lower_clean(
        "enum Slot { Value(i32), Empty } \
         func pick(slot: Slot) -> i32 { \
           match slot { \
             Slot::Value(n @ (1 | 2)) => n, \
             Slot::Value(_) => 3, \
             Slot::Empty => 0, \
           } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "pick");
    let binding = local_named(&fixture, body, "n");
    assert_eq!(binding_assignment_count(body, binding), 2);
    let constants = compared_int_constants(body);
    assert!(constants.contains(&1) && constants.contains(&2));
}

#[test]
fn if_let_and_while_let_use_the_same_at_expansion() {
    let (fixture, hir, mir) = lower_clean(
        "func pick(value: i32) -> i32 { \
           if let n @ (1 | 2) = value { n } else { 0 } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "pick");
    let binding = local_named(&fixture, body, "n");
    assert_eq!(binding_assignment_count(body, binding), 2);

    let (fixture, hir, mir) = lower_clean(
        "func scan(start: i32) -> i32 { \
           let mut value = start; \
           let mut total = 0; \
           while let n @ (1 | 2) = value { \
             total += n; \
             value += 1; \
           } \
           total \
         }",
    );
    let body = function(&fixture, &hir, &mir, "scan");
    let binding = local_named(&fixture, body, "n");
    assert_eq!(binding_assignment_count(body, binding), 2);
}

#[test]
fn for_loop_uses_the_same_at_expansion() {
    let (fixture, hir, mir) = lower_clean(
        "func main() -> i32 { \
           let flags: [bool; 2] = [true, false]; \
           let mut count = 0; \
           for flag @ (true | false) in flags { \
             if flag { count += 1; } \
           } \
           count \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let binding = local_named(&fixture, body, "flag");
    assert_eq!(
        binding_assignment_count(body, binding),
        2,
        "the for pattern expands both alternatives"
    );
}

#[test]
fn a_guard_failure_routes_to_the_next_arm() {
    let (fixture, hir, mir) = lower_clean(
        "enum Mode { A(i32), B(i32), C } \
         func pick(mode: Mode) -> i32 { \
           match mode { \
             Mode::A(n) | Mode::B(n) if n > 0 => 1, \
             Mode::A(_) => 2, \
             Mode::B(_) => 3, \
             Mode::C => 4, \
           } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "pick");
    let mut guard_blocks = 0;
    for block in body.blocks.iter() {
        let has_guard_comparison = block.statements.iter().any(|statement| {
            matches!(
                statement.kind,
                crate::statement::StatementKind::Assign {
                    rvalue: Rvalue::Binary { op: BinOp::Gt, .. },
                    ..
                }
            )
        });
        if !has_guard_comparison {
            continue;
        }
        guard_blocks += 1;
        let TerminatorKind::SwitchInt { otherwise, .. } = &block.terminator.kind else {
            panic!("a guard comparison ends in a branch");
        };
        let target = body.block(*otherwise);
        let TerminatorKind::SwitchInt { targets, .. } = &target.terminator.kind else {
            panic!("a failed guard enters the next arm's tag test");
        };
        assert!(
            targets.iter().any(|target| target.value == 0),
            "the guard failure must test Mode::A of the next arm, not another alternative"
        );
    }
    assert_eq!(guard_blocks, 2, "each alternative has one guard block");
}
