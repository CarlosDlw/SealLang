//! Union construction, projection, and initialization in MIR.

use seal_def::DefId;

use crate::init::{Init, analyze, path_of, state_of};
use crate::validate::ValidationError;
use crate::{AggregateKind, Operand, Place, PlaceRoot, Projection, Rvalue, StatementKind};

use super::support::{Fixture, assignment, function, local_named, lower_clean};

fn union_adt(fixture: &super::support::Fixture, hir: &seal_hir::Hir, name: &str) -> DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Union && fixture.symbol(data.name) == name
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no union named `{name}`"))
}

#[test]
fn a_union_literal_lowers_to_a_union_aggregate() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> Value { Value { b: 1.5 } }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let block = body.block(body.entry);
    let (_, rvalue) = assignment(&block.statements[0]);
    let Rvalue::Aggregate { kind, fields } = rvalue else {
        panic!("expected an aggregate, got {rvalue:?}");
    };
    let AggregateKind::Union { adt, field, .. } = kind else {
        panic!("expected a union aggregate, got {kind:?}");
    };
    assert_eq!(*adt, union_adt(&fixture, &hir, "Value"));
    assert_eq!(fixture.symbol(hir.definitions().name(*field)), "b");
    assert_eq!(fields.len(), 1);
    assert_eq!(fixture.symbol(hir.definitions().name(fields[0].0)), "b");
}

#[test]
fn a_union_field_read_lowers_to_a_union_projection() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let value = Value { a: 7u32 }; \
           value.a \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let place = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: Rvalue::Use(Operand::Copy(place)),
                ..
            } if place
                .projections
                .iter()
                .any(|projection| matches!(projection, Projection::UnionField(_))) =>
            {
                Some(place.clone())
            }
            _ => None,
        })
        .expect("the read of `value.a` projects a union field");
    assert!(matches!(
        place.projections.last(),
        Some(Projection::UnionField(_))
    ));
}

#[test]
fn a_union_field_write_lowers_to_a_union_projection() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: u32 } \
         func main() { \
           let mut value = Value { a: 1u32 }; \
           value.b = 2u32; \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let written = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign { place, .. } if !place.projections.is_empty() => Some(place),
            _ => None,
        })
        .expect("the write projects the field");
    assert!(matches!(
        written.projections.last(),
        Some(Projection::UnionField(_))
    ));
}

#[test]
fn an_initialized_union_field_has_a_value() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: u32 } \
         func main() -> u32 { \
           let value = Value { a: 7u32 }; \
           value.a \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let info = analyze(&hir, body);
    let value = local_named(&fixture, body, "value");
    let field = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: Rvalue::Use(Operand::Copy(place)),
                ..
            } => place
                .projections
                .iter()
                .find_map(|projection| match projection {
                    Projection::UnionField(field) => Some(*field),
                    _ => None,
                }),
            _ => None,
        })
        .expect("the read projects a union field");
    let place = Place {
        root: PlaceRoot::Local(value),
        projections: vec![Projection::UnionField(field)],
    };
    let state = state_of(
        &info.exit[body.entry.index() as usize],
        &place,
        hir.ty_ctxt(),
        body.local(value).ty,
    );
    assert_eq!(state, Init::Initialized);
}

#[test]
fn moving_a_union_field_moves_the_whole_union() {
    let (fixture, hir, mir) = lower_clean(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = value.pair; \
           drop(moved); \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let value = local_named(&fixture, body, "value");
    let info = analyze(&hir, body);
    let last = info.exit.last().expect("the body has blocks").clone();
    let place = Place {
        root: PlaceRoot::Local(value),
        projections: Vec::new(),
    };
    assert_eq!(
        state_of(&last, &place, hir.ty_ctxt(), body.local(value).ty),
        Init::Moved,
        "moving the active field consumes the whole union"
    );
}

#[test]
fn a_union_projection_keeps_the_union_prefix_in_its_path() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32 } \
         func main() -> u32 { \
           let value = Value { a: 1u32 }; \
           value.a \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let field = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: Rvalue::Use(Operand::Copy(place)),
                ..
            } => place
                .projections
                .iter()
                .find_map(|projection| match projection {
                    Projection::UnionField(field) => Some(*field),
                    _ => None,
                }),
            _ => None,
        })
        .expect("the read projects a union field");
    let value = local_named(&fixture, body, "value");
    let place = Place {
        root: PlaceRoot::Local(value),
        projections: vec![Projection::UnionField(field)],
    };
    let (root, path) = path_of(&place).expect("the place stays in this frame");
    assert_eq!(root, value);
    assert_eq!(path, vec![seal_ty::PathElem::UnionField(field)]);
}

#[test]
fn a_union_with_a_destructor_drops_as_a_single_value() {
    let fixture = Fixture::new(
        "union Value { a: u32 } \
         func main() { let value = Value { a: 1u32 }; }",
    );
    let (hir, mut mir) = fixture.lower_with_destructors(&["Value"]);
    fixture.assert_clean();
    crate::elaborate_drops(&hir, &mut mir).expect("drop elaboration succeeds");
    mir.validate_with(&hir)
        .expect("elaborated MIR keeps its invariants");
    let body = function(&fixture, &hir, &mir, "main");
    let value = local_named(&fixture, body, "value");
    let drops: Vec<&Place> = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .filter_map(|statement| match &statement.kind {
            StatementKind::Drop { place, .. } => Some(place),
            _ => None,
        })
        .collect();
    assert_eq!(drops.len(), 1, "the union drops once, got {drops:?}");
    assert_eq!(drops[0].root, PlaceRoot::Local(value));
    assert!(
        drops[0].projections.is_empty(),
        "the union destructor runs for the whole value, got {drops:?}"
    );
}

#[test]
fn validation_rejects_a_union_aggregate_with_two_fields() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: u32 } \
         func main() -> Value { Value { a: 1u32 } }",
    );
    let mut body = function(&fixture, &hir, &mir, "main").clone();
    let block = body.entry;
    let statement = body.blocks[block]
        .statements
        .iter_mut()
        .find(|statement| {
            matches!(
                statement.kind,
                StatementKind::Assign {
                    rvalue: Rvalue::Aggregate {
                        kind: AggregateKind::Union { .. },
                        ..
                    },
                    ..
                }
            )
        })
        .expect("the body builds a union");
    let StatementKind::Assign {
        rvalue: Rvalue::Aggregate { fields, .. },
        ..
    } = &mut statement.kind
    else {
        panic!("expected a union aggregate");
    };
    let extra = fields[0].clone();
    fields.push(extra);
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::UnionAggregateFieldCount { block, found: 2 })
    );
}

#[test]
fn validation_rejects_a_union_aggregate_for_a_struct() {
    let (fixture, hir, mir) = lower_clean(
        "struct Pair { x: u32 } \
         union Value { a: u32 } \
         func main() -> Value { Value { a: 1u32 } }",
    );
    let mut body = function(&fixture, &hir, &mir, "main").clone();
    let block = body.entry;
    let statement = body.blocks[block]
        .statements
        .iter_mut()
        .find(|statement| {
            matches!(
                statement.kind,
                StatementKind::Assign {
                    rvalue: Rvalue::Aggregate { .. },
                    ..
                }
            )
        })
        .expect("the body builds a union");
    let StatementKind::Assign {
        rvalue: Rvalue::Aggregate { kind, .. },
        ..
    } = &mut statement.kind
    else {
        panic!("expected a union aggregate");
    };
    let AggregateKind::Union { adt, .. } = kind else {
        panic!("expected a union aggregate");
    };
    let pair = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == seal_def::DefKind::Struct)
        .map(|(id, _)| id)
        .expect("the source declares a struct");
    *adt = pair;
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::UnionAggregateNotUnion { block, adt: pair })
    );
}

#[test]
fn validation_rejects_a_union_aggregate_whose_field_list_disagrees() {
    let (fixture, hir, mir) = lower_clean(
        "union Value { a: u32, b: u32 } \
         func main() -> Value { Value { a: 1u32 } }",
    );
    let mut body = function(&fixture, &hir, &mir, "main").clone();
    let block = body.entry;
    let statement = body.blocks[block]
        .statements
        .iter_mut()
        .find(|statement| {
            matches!(
                statement.kind,
                StatementKind::Assign {
                    rvalue: Rvalue::Aggregate {
                        kind: AggregateKind::Union { .. },
                        ..
                    },
                    ..
                }
            )
        })
        .expect("the body builds a union");
    let StatementKind::Assign {
        rvalue:
            Rvalue::Aggregate {
                kind: AggregateKind::Union { field, .. },
                fields,
            },
        ..
    } = &mut statement.kind
    else {
        panic!("expected a union aggregate");
    };
    let value = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == seal_def::DefKind::Union)
        .map(|(id, _)| id)
        .expect("the source declares a union");
    let adt_id = hir.adt(value).expect("a union has an aggregate id");
    let other = hir
        .ty_ctxt()
        .adt(adt_id)
        .fields
        .iter()
        .map(|field| field.def)
        .find(|candidate| *candidate != fields[0].0)
        .expect("the union declares a second field");
    // Point the kind at the other declared field: it exists, so the operand and
    // the kind disagree instead of the field being unknown.
    *field = other;
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::UnionAggregateFieldMismatch { block })
    );
}
