//! Faults: unimplemented operations and broken invariants are errors, not UB.

use seal_interp::ConstValue;
use seal_mir::{LocalId, Place, PlaceRoot, Rvalue, StatementKind};

use super::support::{Arg, Fixture, int};
use crate::{FaultKind, VmError};

#[test]
fn a_fault_names_the_span_of_the_access() {
    // The fault is attached to the expression that performed it, not to the
    // function that contains it, and the frames name every call on the way.
    let source = "func overrun(index: usize) -> i32 {\n\
           let values = [1, 2, 3];\n\
           let base = &values[0] as *raw i32;\n\
           unsafe { base.add(index).read() }\n\
         }";
    let fixture = Fixture::clean(source);
    let error = fixture.expect_code("overrun", &[Arg::Int(1000)], "E2329");
    let span = error
        .span()
        .expect("a fault names the source it happened in");
    let start = span.lo().to_usize();
    let end = span.hi().to_usize();
    assert!(end <= source.len(), "the span is inside the source");
    let snippet = &source[start..end];
    assert!(
        snippet.contains("base.add(index)"),
        "the span names the access, found {snippet:?}"
    );
    let frames = error.backtrace().frames();
    assert_eq!(frames.len(), 1, "the access happened in the entry function");
    assert_eq!(
        frames[0].def,
        fixture.definition("overrun"),
        "the frame names the function that ran it"
    );
}

#[test]
fn a_type_information_query_reads_the_layout() {
    let fixture = Fixture::clean(
        "struct Pair { first: i32, second: u64 }\n\
         func size() -> usize { size_of::<Pair>() }\n\
         func align() -> usize { align_of::<Pair>() }",
    );
    assert_eq!(int(&fixture.call("size", &[]).expect("size")), 16);
    assert_eq!(int(&fixture.call("align", &[]).expect("align")), 8);
}

#[test]
fn an_operation_the_vm_cannot_perform_is_e2329() {
    // A call through an extern function pointer needs a foreign target this value
    // model does not have, so the VM reports it instead of inventing one.
    let fixture = Fixture::compile_edited("func run() -> i32 { 1 }", |_, mir| {
        for body in mir.bodies.iter_mut() {
            for block in body.blocks.iter_mut() {
                for statement in &mut block.statements {
                    if let StatementKind::Assign { rvalue, .. } = &mut statement.kind {
                        *rvalue = Rvalue::IndirectCall {
                            callee: seal_mir::Operand::Copy(Place {
                                root: PlaceRoot::Local(
                                    LocalId::from_u32(0).expect("the return local"),
                                ),
                                projections: Vec::new(),
                            }),
                            args: Vec::new(),
                            arg_spans: Vec::new(),
                        };
                    }
                }
            }
        }
    });
    let error = fixture.expect_code("run", &[], "E2329");
    let VmError::Unsupported { operation, .. } = &error else {
        panic!("expected an unsupported operation, found {error:?}");
    };
    assert_eq!(operation, "indirect call");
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
