//! MIR lowering of shorthand receivers and concrete `Self` aggregates.

use seal_def::{DefId, DefKind};
use seal_ty::{RefKind, VariantIdx};

use crate::rvalue::{AggregateKind, Rvalue};
use crate::terminator::TerminatorKind;

use super::support::{assignment, function, lower_clean};

fn call_named<'a>(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    body: &'a crate::body::Body,
    name: &str,
) -> Option<(DefId, &'a [crate::operand::Operand])> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| {
            let (_, rvalue) = assignment(statement);
            let Rvalue::Call { target, args, .. } = rvalue else {
                return None;
            };
            let function = target.instance().def;
            (fixture.symbol(hir.definitions().name(function)) == name)
                .then_some((function, args.as_slice()))
        })
}

fn aggregate_kind(body: &crate::body::Body) -> &AggregateKind {
    let block = body.block(body.entry);
    let (_, rvalue) = assignment(&block.statements[0]);
    match rvalue {
        Rvalue::Aggregate { kind, .. } => kind,
        other => panic!("expected an aggregate, got {other:?}"),
    }
}

fn aggregate_fields(body: &crate::body::Body) -> usize {
    let block = body.block(body.entry);
    let (_, rvalue) = assignment(&block.statements[0]);
    match rvalue {
        Rvalue::Aggregate { fields, .. } => fields.len(),
        other => panic!("expected an aggregate, got {other:?}"),
    }
}

#[test]
fn shorthand_receivers_lower_to_the_same_calls_and_borrows() {
    let source = "\
        struct Point { x: i32, y: i32 } \
        impl Point { \
            func new(x: i32, y: i32) -> Self { Self { x: x, y: y } } \
            func sum(*self) -> i32 { (*self).x + (*self).y } \
            func shift(*mut self, dx: i32, dy: i32) { \
                (*self).x += dx; \
                (*self).y += dy; \
            } \
        } \
        func main() -> i32 { \
            let mut point = Point::new(1, 2); \
            point.shift(3, 4); \
            point.sum() \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let shift = call_named(&fixture, &hir, body, "shift").expect("shift is called");
    assert_eq!(shift.1.len(), 3, "receiver plus two arguments");
    let sum = call_named(&fixture, &hir, body, "sum").expect("sum is called");
    assert_eq!(sum.1.len(), 1, "only the receiver");

    let borrows: Vec<&Rvalue> = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(|statement| assignment(statement).1)
        .filter(|rvalue| matches!(rvalue, Rvalue::Ref { .. }))
        .collect();
    assert_eq!(borrows.len(), 2);
    assert!(matches!(
        borrows[0],
        Rvalue::Ref {
            kind: RefKind::Exclusive,
            ..
        }
    ));
    assert!(matches!(
        borrows[1],
        Rvalue::Ref {
            kind: RefKind::Shared,
            ..
        }
    ));
}

#[test]
fn self_constructors_lower_to_concrete_aggregates() {
    let source = "\
        struct Pair<T> { left: T, right: T } \
        union Slot { integer: u32, float: f32 } \
        enum Mode { Idle, Code(i32), Named { value: i32 } } \
        impl<T> Pair<T> { \
            func make(left: T, right: T) -> Self { \
                Self { left: left, right: right } \
            } \
        } \
        impl Slot { \
            func from_int(value: u32) -> Self { Self { integer: value } } \
        } \
        impl Mode { \
            func idle() -> Self { Self::Idle } \
            func code(value: i32) -> Self { Self::Code(value) } \
            func named(value: i32) -> Self { Self::Named { value: value } } \
            func label(self) -> i32 { \
                match self { \
                    Self::Idle => 0, \
                    Self::Code(value) => value, \
                    Self::Named { value } => value, \
                } \
            } \
        } \
        func main() {}";
    let (fixture, hir, mir) = lower_clean(source);
    let find_adt = |name: &str| {
        hir.definitions()
            .iter_enumerated()
            .find(|(_, data)| {
                matches!(data.kind, DefKind::Struct | DefKind::Enum | DefKind::Union)
                    && fixture.symbol(data.name) == name
            })
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("no aggregate `{name}`"))
    };

    let pair = find_adt("Pair");
    let body = function(&fixture, &hir, &mir, "make");
    match aggregate_kind(body) {
        AggregateKind::Struct { adt, .. } => assert_eq!(*adt, pair),
        other => panic!("expected a struct aggregate, got {other:?}"),
    }
    assert_eq!(aggregate_fields(body), 2);

    let slot = find_adt("Slot");
    let body = function(&fixture, &hir, &mir, "from_int");
    match aggregate_kind(body) {
        AggregateKind::Union { adt, .. } => assert_eq!(*adt, slot),
        other => panic!("expected a union aggregate, got {other:?}"),
    }
    assert_eq!(aggregate_fields(body), 1);

    let mode = find_adt("Mode");
    for (name, variant, fields) in [("idle", 0, 0), ("code", 1, 1), ("named", 2, 1)] {
        let body = function(&fixture, &hir, &mir, name);
        match aggregate_kind(body) {
            AggregateKind::Variant {
                adt,
                variant: lowered,
                ..
            } => {
                assert_eq!(*adt, mode);
                assert_eq!(
                    *lowered,
                    VariantIdx::from_u32(variant).expect("small index")
                );
            }
            other => panic!("expected a variant aggregate for {name}, got {other:?}"),
        }
        assert_eq!(aggregate_fields(body), fields, "{name}");
    }

    let body = function(&fixture, &hir, &mir, "label");
    let switch = body
        .blocks
        .iter()
        .map(|block| &block.terminator)
        .find_map(|terminator| match &terminator.kind {
            TerminatorKind::SwitchInt { targets, .. } if !targets.is_empty() => Some(targets),
            _ => None,
        })
        .expect("matching on `Self` lowers to a discriminant switch");
    assert!(
        !switch.is_empty(),
        "matching on `Self` branches on the discriminant"
    );
}
