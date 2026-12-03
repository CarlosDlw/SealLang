//! Faults: unimplemented operations and broken invariants are errors, not UB.

use seal_interp::ConstValue;
use seal_mir::{LocalId, PlaceRoot};

use super::support::{Arg, Fixture};
use crate::{FaultKind, VmError};

#[test]
fn an_unimplemented_intrinsic_is_e2329() {
    let fixture = Fixture::clean("func size() -> usize { size_of::<i32>() }");
    let error = fixture.expect_code("size", &[], "E2329");
    let VmError::Unsupported { operation, .. } = &error else {
        panic!("expected an unsupported operation, found {error:?}");
    };
    assert!(
        operation.contains("type information"),
        "the error names the missing feature: {operation}"
    );
    assert_eq!(error.backtrace().len(), 1);
}

#[test]
fn a_missing_local_is_an_internal_fault_not_ub() {
    let fixture = Fixture::compile_edited("func value(seed: i32) -> i32 { seed + 1 }", |_, mir| {
        for body in mir.bodies.iter_mut() {
            for block in body.blocks.iter_mut() {
                for statement in &mut block.statements {
                    for place in statement_places(&mut statement.kind) {
                        place.root =
                            PlaceRoot::Local(LocalId::from_u32(99).expect("representable"));
                    }
                }
            }
        }
    });
    let error = fixture.expect_error("value", &[Arg::Int(1)]);
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: FaultKind::MissingLocal { .. },
                ..
            }
        ),
        "got {error:?}"
    );
    assert_eq!(error.code().code(), "E2329");
}

#[test]
fn reading_a_local_after_a_move_is_a_fault() {
    let fixture = Fixture::compile_edited("func value(seed: i32) -> i32 { seed }", |hir, mir| {
        use seal_mir::{Operand, Place, Rvalue, Statement, TerminatorKind};
        let def = hir
            .definitions()
            .iter_enumerated()
            .find(|(_, data)| data.kind == seal_def::DefKind::Function)
            .map(|(def, _)| def)
            .expect("a function");
        for body in mir.bodies.iter_mut() {
            if body.owner != def {
                continue;
            }
            let entry = body.entry;
            let return_place = Place::local(LocalId::from_u32(0).expect("representable"));
            let parameter = Place::local(LocalId::from_u32(1).expect("representable"));
            let block = &mut body.blocks[entry];
            block.statements.clear();
            // Move the parameter out, then read it again: the second read is the
            // fault a compiler bug would produce, and it must not be UB.
            block.statements.push(Statement::assign(
                return_place.clone(),
                Rvalue::Use(Operand::Move(parameter.clone())),
                seal_span::Span::default(),
            ));
            block.statements.push(Statement::assign(
                return_place,
                Rvalue::Use(Operand::Copy(parameter)),
                seal_span::Span::default(),
            ));
            block.terminator.kind = TerminatorKind::Return;
        }
    });
    let error = fixture.expect_error("value", &[Arg::Int(1)]);
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: FaultKind::UninitializedPlace,
                ..
            }
        ),
        "got {error:?}"
    );
}

#[test]
fn a_type_mismatch_between_mir_and_value_is_a_fault() {
    let fixture = Fixture::clean("func value(seed: i32) -> i32 { seed }");
    let def = fixture.definition("value");
    let error = fixture
        .vm()
        .run(def, &[ConstValue::Bool(true)])
        .expect_err("a boolean is not an integer");
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: FaultKind::ArgumentType { .. },
                ..
            }
        ),
        "got {error:?}"
    );
}

/// Returns the places a statement writes and reads, for a test rewrite.
fn statement_places(kind: &mut seal_mir::StatementKind) -> Vec<&mut seal_mir::Place> {
    use seal_mir::StatementKind;
    match kind {
        StatementKind::Assign { place, .. } => vec![place],
        _ => Vec::new(),
    }
}
