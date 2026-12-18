//! Struct and variant pattern lowering through references.

use seal_ty::RefKind;

use crate::operand::Operand;
use crate::place::Projection;
use crate::rvalue::{BinOp, Rvalue};

use super::support::{assignment, assignments, function, local_named, lower_clean};

#[test]
fn a_variant_pattern_reads_the_tag_through_a_reference() {
    let (fixture, hir, mir) = lower_clean(
        "enum Mode { On, Off(i32) } \
         func f(mode: *Mode) -> i32 { match mode { Mode::Off(value) => value, Mode::On => 0 } }",
    );
    let body = function(&fixture, &hir, &mir, "f");
    let mut deref_tag = false;
    for block in body.blocks.iter() {
        for statement in &block.statements {
            let (_, rvalue) = assignment(statement);
            let Rvalue::Discriminant(place) = rvalue else {
                continue;
            };
            if place
                .projections
                .iter()
                .any(|projection| matches!(projection, Projection::Deref))
            {
                deref_tag = true;
            }
        }
    }
    assert!(
        deref_tag,
        "the tag is read after dereferencing the scrutinee"
    );
}

#[test]
fn a_non_copy_field_binding_borrows_the_dereferenced_field() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func read(holder: *Holder) -> i32 { \
           match holder { Holder { token } => (*token).value } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "read");
    let token = local_named(&fixture, body, "token");
    assert_eq!(fixture.ty_text(&hir, body.local(token).ty), "*Token");

    let (_, rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(token))
        .expect("the binding is assigned");
    let Rvalue::Ref { place, kind } = rvalue else {
        panic!("a non-`Copy` binding borrows its field, got {rvalue:?}");
    };
    assert_eq!(*kind, RefKind::Shared);
    assert!(matches!(
        place.projections(),
        [Projection::Deref, Projection::Field(_)]
    ));
}

#[test]
fn an_exclusive_non_copy_field_binding_borrows_exclusively() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func write(holder: *mut Holder) -> i32 { \
           match holder { Holder { token } => (*token).value } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "write");
    let token = local_named(&fixture, body, "token");
    assert_eq!(fixture.ty_text(&hir, body.local(token).ty), "*mut Token");

    let (_, rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(token))
        .expect("the binding is assigned");
    assert!(matches!(
        rvalue,
        Rvalue::Ref {
            kind: RefKind::Exclusive,
            ..
        }
    ));
}

#[test]
fn a_struct_field_pattern_reads_through_a_reference() {
    let (fixture, hir, mir) = lower_clean(
        "struct Point { x: i32 } \
         func f(point: *Point) -> i32 { match point { Point { x } => x } }",
    );
    let body = function(&fixture, &hir, &mir, "f");
    let mut deref_field = false;
    for block in body.blocks.iter() {
        for statement in &block.statements {
            let (_, rvalue) = assignment(statement);
            let Rvalue::Use(Operand::Copy(place)) = rvalue else {
                continue;
            };
            let mut derefs = false;
            let mut fields = false;
            for projection in &place.projections {
                match projection {
                    Projection::Deref => derefs = true,
                    Projection::Field(_) => fields = true,
                    _ => {}
                }
            }
            if derefs && fields {
                deref_field = true;
            }
        }
    }
    assert!(
        deref_field,
        "the binding reads a field of the dereferenced scrutinee"
    );
}

#[test]
fn an_explicit_reference_pattern_dereferences_once_before_binding() {
    let (fixture, hir, mir) = lower_clean("func f(value: *i32) -> i32 { match value { &x => x } }");
    let body = function(&fixture, &hir, &mir, "f");
    let x = local_named(&fixture, body, "x");
    assert_eq!(fixture.ty_text(&hir, body.local(x).ty), "i32");
    let (_, rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(x))
        .expect("the binding is assigned");
    let Rvalue::Use(Operand::Copy(place)) = rvalue else {
        panic!("a value binding copies its matched place, got {rvalue:?}");
    };
    assert!(matches!(place.projections(), [Projection::Deref]));
}

#[test]
fn an_explicit_ref_mut_binding_borrows_through_the_reference_pattern() {
    let (fixture, hir, mir) = lower_clean(
        "func f(value: *mut i32) -> i32 { \
           match value { &mut ref mut x => { *x = 1; *x } } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "f");
    let x = local_named(&fixture, body, "x");
    assert_eq!(fixture.ty_text(&hir, body.local(x).ty), "*mut i32");
    let (_, rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(x))
        .expect("the binding is assigned");
    let Rvalue::Ref {
        place,
        kind: RefKind::Exclusive,
    } = rvalue
    else {
        panic!("an explicit `&mut` binding borrows exclusively, got {rvalue:?}");
    };
    assert!(matches!(place.projections(), [Projection::Deref]));
}

#[test]
fn a_ref_binding_of_a_copy_value_borrows_shared() {
    let (fixture, hir, mir) =
        lower_clean("func f(value: i32) -> i32 { match value { ref x => *x } }");
    let body = function(&fixture, &hir, &mir, "f");
    let x = local_named(&fixture, body, "x");
    assert_eq!(fixture.ty_text(&hir, body.local(x).ty), "*i32");
    let (_, rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(x))
        .expect("the binding is assigned");
    assert!(matches!(
        rvalue,
        Rvalue::Ref {
            kind: RefKind::Shared,
            ..
        }
    ));
}

#[test]
fn a_literal_pattern_dereferences_every_reference_layer() {
    let (fixture, hir, mir) =
        lower_clean("func f(value: **i32) -> i32 { match value { 0 => 0, _ => 1 } }");
    let body = function(&fixture, &hir, &mir, "f");
    let mut compared_through_two_derefs = false;
    for (_, rvalue) in assignments(body) {
        let Rvalue::Binary {
            op: BinOp::Eq,
            lhs: Operand::Copy(place),
            ..
        } = rvalue
        else {
            continue;
        };
        let derefs = place
            .projections()
            .iter()
            .filter(|projection| matches!(projection, Projection::Deref))
            .count();
        if derefs == 2 {
            compared_through_two_derefs = true;
        }
    }
    assert!(
        compared_through_two_derefs,
        "the literal test must dereference both reference layers"
    );
}

#[test]
fn a_guard_reading_an_exclusive_reference_binding_materializes_its_pointer() {
    let (fixture, hir, mir) = lower_clean(
        "func f(pointer: *mut i32) -> i32 { \
           match *pointer { \
             ref mut x if { let alias = x; true } => *x, \
             _ => 0, \
           } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "f");
    let region = &body.guard_regions[0];
    assert_eq!(region.exclusive_reference_sources, vec![true]);
    let x = local_named(&fixture, body, "x");
    let (binding_place, binding_rvalue) = assignments(body)
        .into_iter()
        .find(|(place, _)| place.local_id() == Some(x))
        .expect("the binding is assigned");
    assert_eq!(binding_place.local_id(), Some(x));
    assert!(matches!(
        binding_rvalue,
        Rvalue::Ref {
            kind: RefKind::Exclusive,
            ..
        }
    ));
}
