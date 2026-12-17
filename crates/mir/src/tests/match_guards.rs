//! MIR lowering and validation of `match` guards over non-`Copy` bindings.

use seal_span::Span;

use super::support::{assignments, function, local_named, lower_clean};
use crate::body::Body;
use crate::id::BasicBlockId;
use crate::operand::Operand;
use crate::place::{Place, Projection};
use crate::rvalue::{BinOp, Rvalue};
use crate::statement::StatementKind;
use crate::terminator::TerminatorKind;
use crate::validate::ValidationError;

/// Returns the blocks on the guard path, stopping at its success and failure.
fn guard_path_blocks(
    body: &Body,
    start: BasicBlockId,
    success: BasicBlockId,
    failure: BasicBlockId,
) -> Vec<BasicBlockId> {
    let mut visited = vec![false; body.blocks.len()];
    let mut pending = vec![start];
    let mut blocks = Vec::new();
    while let Some(block) = pending.pop() {
        if block == success || block == failure || visited[block.index() as usize] {
            continue;
        }
        visited[block.index() as usize] = true;
        blocks.push(block);
        for target in body.block(block).terminator.kind.successors() {
            if target != success && target != failure {
                pending.push(target);
            }
        }
    }
    blocks
}

fn place_starts_with(place: &Place, source: &Place) -> bool {
    place.root == source.root
        && place.projections.len() >= source.projections.len()
        && place
            .projections
            .iter()
            .zip(&source.projections)
            .all(|(left, right)| left == right)
}

#[test]
fn a_guard_reads_the_source_place_without_moving_or_binding_before_success() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if token.value > 0 => token.value, \
             _ => 0, \
           } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "check");
    assert_eq!(body.guard_regions.len(), 1);
    let region = &body.guard_regions[0];
    let token = local_named(&fixture, body, "token");
    assert_eq!(region.bindings, vec![token]);
    assert_eq!(region.sources.len(), 1);
    let source = &region.sources[0];
    assert!(
        source
            .projections
            .iter()
            .any(|projection| matches!(projection, Projection::VariantField { .. })),
        "the binding source must be the variant payload place"
    );

    let guard_blocks = guard_path_blocks(body, region.start, region.success, region.failure);
    assert!(!guard_blocks.is_empty());
    let mut read_source_field = false;
    let mut guard_reads_binding = false;
    let mut guard_moves_source = false;
    for block in guard_blocks {
        for statement in &body.block(block).statements {
            let StatementKind::Assign { place, rvalue } = &statement.kind else {
                continue;
            };
            if place.root == crate::place::PlaceRoot::Local(token) {
                guard_reads_binding = true;
            }
            if let Rvalue::Binary {
                op: BinOp::Gt, lhs, ..
            } = rvalue
            {
                match lhs {
                    Operand::Copy(place) | Operand::Move(place) => {
                        if place_starts_with(place, source)
                            && place.projections.len() > source.projections.len()
                        {
                            read_source_field = true;
                        }
                    }
                    Operand::Constant(_) | Operand::Const(_) => {}
                }
            }
            for operand in operands_of(rvalue) {
                if let Operand::Move(place) = operand
                    && place_starts_with(place, source)
                {
                    guard_moves_source = true;
                }
            }
        }
    }
    assert!(
        read_source_field,
        "the guard must read the projected source field directly"
    );
    assert!(
        !guard_reads_binding,
        "the guard path must not reference the unassigned binding local"
    );
    assert!(
        !guard_moves_source,
        "the guard path must not move the source place"
    );

    let all_token_assignments = assignments(body)
        .into_iter()
        .filter(|(place, _)| *place == &Place::local(token))
        .count();
    assert_eq!(
        all_token_assignments, 1,
        "the binding local is assigned exactly once"
    );
    let success_token_assignments = body
        .block(region.success)
        .statements
        .iter()
        .filter(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Assign { place, .. } if place == &Place::local(token)
            )
        })
        .count();
    assert_eq!(
        success_token_assignments, 1,
        "the only binding assignment is in the success block"
    );
}

#[test]
fn each_or_alternative_routes_its_guard_failure_to_the_next_arm() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token), Other(Token) } \
         func pick(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) | Holder::Other(token) if token.value > 0 => 1, \
             Holder::Full(_) => 2, \
             Holder::Other(_) => 3, \
             Holder::Empty => 4, \
           } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "pick");
    let token = local_named(&fixture, body, "token");
    assert_eq!(body.guard_regions.len(), 2);
    let first = &body.guard_regions[0];
    let second = &body.guard_regions[1];
    assert_eq!(first.failure, second.failure);
    assert_eq!(first.bindings, vec![token]);
    assert_eq!(second.bindings, vec![token]);
    assert_ne!(
        first.sources[0].projections, second.sources[0].projections,
        "each alternative reads its own variant payload"
    );
    for region in [first, second] {
        let TerminatorKind::SwitchInt {
            targets, otherwise, ..
        } = &body.block(region.start).terminator.kind
        else {
            panic!("a guard starts with a branch");
        };
        assert_eq!(*otherwise, region.failure);
        assert!(
            targets
                .iter()
                .any(|target| target.value == 1 && target.target == region.success),
            "a passing guard enters its own success block"
        );
        let assigned = body
            .block(region.success)
            .statements
            .iter()
            .filter(|statement| {
                matches!(
                    &statement.kind,
                    StatementKind::Assign { place, .. } if place == &Place::local(token)
                )
            })
            .count();
        assert_eq!(assigned, 1, "the success block commits the binding once");
    }
    let next_arm = first.failure;
    let TerminatorKind::SwitchInt { targets, .. } = &body.block(next_arm).terminator.kind else {
        panic!("a failed guard enters the next arm's tag test");
    };
    assert!(targets.iter().any(|target| target.value == 1));
}

#[test]
fn validation_rejects_a_guard_that_moves_its_source() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if token.value > 0 => 1, _ => 0 } \
         }",
    );
    let mut body = function(&fixture, &hir, &mir, "check").clone();
    let region = body.guard_regions[0].clone();
    let temp = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| declaration.kind == crate::LocalKind::Temp)
        .map(|(local, _)| local)
        .expect("the body declares a temporary");
    let statement = crate::Statement {
        kind: StatementKind::Assign {
            place: Place::local(temp),
            rvalue: Rvalue::Use(Operand::Move(region.sources[0].clone())),
        },
        span: Span::default(),
    };
    body.blocks[region.start].statements.insert(0, statement);
    let error = body
        .validate_with(&hir)
        .expect_err("moving a guard source must fail validation");
    assert!(matches!(
        error,
        ValidationError::GuardSourceMoved { region: 0, .. }
    ));
}

#[test]
fn validation_rejects_a_success_block_that_skips_a_binding() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if token.value > 0 => 1, _ => 0 } \
         }",
    );
    let mut body = function(&fixture, &hir, &mir, "check").clone();
    let region = body.guard_regions[0].clone();
    let token = region.bindings[0];
    body.blocks[region.success].statements.retain(|statement| {
        !matches!(
            &statement.kind,
            StatementKind::Assign { place, .. } if place == &Place::local(token)
        )
    });
    let error = body
        .validate_with(&hir)
        .expect_err("a success block without its binding must fail validation");
    assert!(matches!(
        error,
        ValidationError::GuardBindingMissingOnSuccess { region: 0, .. }
    ));
}

/// Returns every operand mentioned in `rvalue`.
fn operands_of(rvalue: &Rvalue) -> Vec<&Operand> {
    match rvalue {
        Rvalue::Use(operand)
        | Rvalue::Cast { operand, .. }
        | Rvalue::MakeTraitObject {
            source: operand, ..
        }
        | Rvalue::MakeUnsized {
            source: operand, ..
        }
        | Rvalue::CoerceUnsized {
            source: operand, ..
        }
        | Rvalue::Unary { operand, .. }
        | Rvalue::Repeat { value: operand, .. } => vec![operand],
        Rvalue::Binary { lhs, rhs, .. } => vec![lhs, rhs],
        Rvalue::Call { args, .. } | Rvalue::HostCall { args, .. } => args.iter().collect(),
        Rvalue::IndirectCall { callee, args, .. } => {
            let mut operands = vec![callee];
            operands.extend(args.iter());
            operands
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            let mut operands = vec![receiver];
            operands.extend(args.iter());
            operands
        }
        Rvalue::Intrinsic { args, .. } => args.iter().collect(),
        Rvalue::Aggregate { fields, .. } => fields.iter().map(|(_, operand)| operand).collect(),
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            elements.iter().collect()
        }
        _ => Vec::new(),
    }
}
