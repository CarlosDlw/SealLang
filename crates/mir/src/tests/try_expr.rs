//! MIR lowering of postfix propagation.

use seal_def::DefId;
use seal_hir::ControlFlowVariant;
use seal_index::Idx;
use seal_ty::VariantIdx;

use super::support::{Fixture, function, local_named, lower_clean};
use crate::body::{Body, LocalKind};
use crate::id::{BasicBlockId, LocalId};
use crate::operand::Operand;
use crate::place::{Place, Projection};
use crate::rvalue::{CallTarget, Rvalue};
use crate::statement::{DropKind, StatementKind};
use crate::terminator::TerminatorKind;

/// Protocol definitions used by the propagation fixtures.
const STUBS: &str = "\
enum Result<T, E> { Ok(T), Err(E) } \
impl<T, E> Try<T, E> for Result<T, E> { \
    func branch(self: Self) -> ControlFlow<E, T> { \
        match self { \
            Result::Ok(value) => ControlFlow::Continue(value), \
            Result::Err(error) => ControlFlow::Break(error), \
        } \
    } \
} \
impl<T, E> FromResidual<E> for Result<T, E> { \
    func from_residual(error: E) -> Self { Result::Err(error) } \
}";

fn with_stubs(body: &str) -> String {
    format!("{STUBS} {body}")
}

fn call_target_def(target: &CallTarget) -> Option<DefId> {
    match target {
        CallTarget::Direct { instance, .. } | CallTarget::TraitMethod { instance, .. } => {
            Some(instance.def)
        }
        CallTarget::Closure { instance } => Some(instance.def),
        CallTarget::Extern { .. } | CallTarget::FnTrait { .. } | CallTarget::FnPtr { .. } => None,
    }
}

fn call_locations(
    fixture: &Fixture,
    hir: &seal_hir::Hir,
    body: &Body,
    name: &str,
) -> Vec<(BasicBlockId, usize)> {
    let mut locations = Vec::new();
    for (block_id, block) in body.blocks.iter_enumerated() {
        for (position, statement) in block.statements.iter().enumerate() {
            let StatementKind::Assign {
                rvalue: Rvalue::Call { target, .. },
                ..
            } = &statement.kind
            else {
                continue;
            };
            let Some(function) = call_target_def(target) else {
                continue;
            };
            if fixture.symbol(hir.definitions().name(function)) == name {
                locations.push((block_id, position));
            }
        }
    }
    locations
}

fn discriminant_count(body: &Body) -> usize {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                statement.kind,
                StatementKind::Assign {
                    rvalue: Rvalue::Discriminant(_),
                    ..
                }
            )
        })
        .count()
}

fn switch_count(body: &Body) -> usize {
    body.blocks
        .iter()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::SwitchInt { .. }))
        .count()
}

/// Returns the block that tests the propagation result and its two outcomes.
fn propagation_switch(body: &Body) -> (BasicBlockId, BasicBlockId, BasicBlockId) {
    for (block_id, block) in body.blocks.iter_enumerated() {
        let TerminatorKind::SwitchInt {
            targets, otherwise, ..
        } = &block.terminator.kind
        else {
            continue;
        };
        if targets.len() == 1 && targets[0].value == 0 {
            return (block_id, targets[0].target, *otherwise);
        }
    }
    panic!("the body has no propagation switch");
}

/// Returns the local a `ControlFlow` payload is moved into.
fn payload_destination(
    body: &Body,
    variant: VariantIdx,
    field: DefId,
) -> Option<(LocalId, LocalId)> {
    for block in body.blocks.iter() {
        for statement in &block.statements {
            let StatementKind::Assign {
                place: destination,
                rvalue: Rvalue::Use(operand),
            } = &statement.kind
            else {
                continue;
            };
            let Some(source) = operand.place() else {
                continue;
            };
            let Some(Projection::VariantField {
                variant: payload_variant,
                field: payload_field,
            }) = source.projections().last()
            else {
                continue;
            };
            if *payload_variant == variant
                && *payload_field == field
                && let (Some(source_local), Some(destination_local)) =
                    (source.local_id(), destination.local_id())
            {
                return Some((source_local, destination_local));
            }
        }
    }
    None
}

fn drop_count(body: &Body, local: LocalId) -> usize {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Drop { place, .. } if place.local_id() == Some(local)
            )
        })
        .count()
}

#[test]
fn a_successful_propagation_branches_and_projects_the_output() {
    let source = with_stubs(
        "func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
             let output = value?; \
             Result::Ok(output) \
         }",
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "convert");

    assert_eq!(call_locations(&fixture, &hir, body, "branch").len(), 1);
    assert_eq!(discriminant_count(body), 1);
    assert_eq!(switch_count(body), 1);

    let (_, break_target, continue_target) = propagation_switch(body);
    assert!(
        call_locations(&fixture, &hir, body, "from_residual")
            .iter()
            .all(|(block, _)| *block != continue_target),
        "the successful path does not call `from_residual`"
    );

    let continue_field = hir.control_flow_defs().field(ControlFlowVariant::Continue);
    let (_, destination) = payload_destination(body, VariantIdx::from_usize(1), continue_field)
        .expect("the successful path projects `ControlFlow::Continue`");
    assert_eq!(
        body.local(destination).kind,
        LocalKind::Binding,
        "the output is stored in the binding"
    );
    assert!(
        matches!(
            body.blocks[break_target].terminator.kind,
            TerminatorKind::Return
        ),
        "the failure path returns"
    );
}

#[test]
fn a_failing_propagation_converts_the_residual_and_leaves_the_frame() {
    let source = with_stubs(
        "struct Tracked { value: i32 } \
         func consume(first: Tracked, second: Tracked) { } \
         func convert(value: Result<Tracked, Tracked>) -> Result<Tracked, Tracked> { \
             let tracked = Tracked { value: 9 }; \
             consume(Tracked { value: 1 }, value?); \
             Result::Ok(tracked) \
         }",
    );
    let fixture = Fixture::new(&source);
    let (hir, mut mir) = fixture.lower_with_destructors(&["Tracked"]);
    fixture.assert_clean();
    crate::elaborate_drops(&hir, &mut mir).expect("drop elaboration maintains its invariants");
    mir.validate_with(&hir)
        .expect("drop elaboration maintains the MIR invariants");
    let body = function(&fixture, &hir, &mir, "convert");

    let (_, break_target, _) = propagation_switch(body);
    let break_block = &body.blocks[break_target];
    let return_local = Body::return_local();

    let residual_field = hir.control_flow_defs().field(ControlFlowVariant::Break);
    let mut call_position = None;
    let mut drop_positions = Vec::new();
    for (position, statement) in break_block.statements.iter().enumerate() {
        match &statement.kind {
            StatementKind::Assign {
                place,
                rvalue: Rvalue::Call { target, args, .. },
            } if call_target_def(target).is_some_and(|function| {
                fixture.symbol(hir.definitions().name(function)) == "from_residual"
            }) =>
            {
                assert_eq!(place, &Place::local(return_local));
                let Some(Operand::Move(residual)) = args.first() else {
                    panic!("the residual is moved into `from_residual`");
                };
                assert!(
                    matches!(
                        residual.projections().last(),
                        Some(Projection::VariantField { variant, field })
                            if *variant == VariantIdx::from_usize(0) && *field == residual_field
                    ),
                    "the conversion receives the projected `ControlFlow::Break` payload"
                );
                call_position = Some(position);
            }
            StatementKind::Drop { place, kind } => {
                assert_eq!(*kind, DropKind::Scope);
                drop_positions.push((position, place.local_id()));
            }
            _ => {}
        }
    }
    let call_position = call_position.expect("the failure path calls `from_residual`");
    assert!(
        drop_positions
            .iter()
            .all(|(position, _)| *position > call_position),
        "the conversion runs before the frame drops"
    );
    assert!(
        matches!(break_block.terminator.kind, TerminatorKind::Return),
        "the failure path ends with `Return`"
    );

    let tracked = local_named(&fixture, body, "tracked");
    assert_eq!(
        drop_count(body, tracked),
        1,
        "the scope local is dropped once on the failure path"
    );
    assert!(
        drop_positions.iter().any(|(_, local)| {
            local.is_some_and(|local| body.local(local).kind == LocalKind::Temp)
        }),
        "the statement's initialized temporary is dropped before returning"
    );
}

#[test]
fn a_discarded_output_is_still_dropped_on_success() {
    let source = with_stubs(
        "struct Tracked { value: i32 } \
         func convert(value: Result<Tracked, Tracked>) -> Result<Tracked, Tracked> { \
             value?; \
             Result::Ok(Tracked { value: 0 }) \
         }",
    );
    let fixture = Fixture::new(&source);
    let (hir, mut mir) = fixture.lower_with_destructors(&["Tracked"]);
    fixture.assert_clean();
    crate::elaborate_drops(&hir, &mut mir).expect("drop elaboration maintains its invariants");
    mir.validate_with(&hir)
        .expect("drop elaboration maintains the MIR invariants");
    let body = function(&fixture, &hir, &mir, "convert");

    let continue_field = hir.control_flow_defs().field(ControlFlowVariant::Continue);
    let (_, output) = payload_destination(body, VariantIdx::from_usize(1), continue_field)
        .expect("the successful path projects `ControlFlow::Continue`");
    assert_eq!(body.local(output).kind, LocalKind::Temp);
    assert_eq!(
        drop_count(body, output),
        1,
        "the discarded output temporary is dropped exactly once"
    );
}

#[test]
fn nested_propagation_lowers_in_source_order() {
    let source = with_stubs(
        "func convert(first: Result<i32, i32>, second: Result<i32, i32>) -> Result<i32, i32> { \
             let sum = first? + second?; \
             Result::Ok(sum) \
         }",
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "convert");

    let calls = call_locations(&fixture, &hir, body, "branch");
    assert_eq!(calls.len(), 2);
    assert_eq!(switch_count(body), 2);
    let (first_switch, _, first_continue) = propagation_switch(body);
    assert!(calls[0].0 <= first_switch);
    assert_eq!(
        calls[1].0, first_continue,
        "the second carrier is evaluated on the first success path"
    );
    assert!(
        calls[1].0.index() > calls[0].0.index(),
        "the outer propagation is lowered after the inner one"
    );
}

#[test]
fn a_non_copy_carrier_is_moved_into_branch() {
    let source = with_stubs(
        "struct Payload { value: i32 } \
         func convert(value: Result<Payload, i32>) -> Result<Payload, i32> { \
             let output = value?; \
             Result::Ok(output) \
         }",
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "convert");
    let branch = call_locations(&fixture, &hir, body, "branch");
    assert_eq!(branch.len(), 1);

    let (block, position) = branch[0];
    let StatementKind::Assign {
        rvalue: Rvalue::Call { args, .. },
        ..
    } = &body.blocks[block].statements[position].kind
    else {
        panic!("the branch call is an assignment");
    };
    assert!(
        matches!(args.first(), Some(Operand::Move(place)) if place.local_id() == Some(local_named(&fixture, body, "value"))),
        "the non-`Copy` carrier is moved into `branch`"
    );
}
