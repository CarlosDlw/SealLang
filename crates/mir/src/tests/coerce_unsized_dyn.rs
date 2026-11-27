//! MIR lowering for an owning wrapper whose terminal is a trait object.

use super::support::{Fixture, assignments, function, lower_clean};
use crate::operand::Operand;
use crate::rvalue::Rvalue;

const WRAPPERS: &str = "\
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle {
  radius: i32,
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius }
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

func make(pointer: *raw mut Circle) -> Owner<Circle> {
  Owner { pointer: Ptr { raw: pointer }, state: 7 }
}
";

fn coerce_statement<'a>(
    fixture: &Fixture,
    hir: &seal_hir::Hir,
    body: &'a crate::Body,
) -> (&'a crate::Place, &'a Rvalue) {
    assignments(body)
        .into_iter()
        .find(|(_, rvalue)| matches!(rvalue, Rvalue::CoerceUnsized { .. }))
        .unwrap_or_else(|| {
            panic!(
                "no owning unsizing rvalue in `{}`",
                fixture.symbol(hir.definitions().name(body.owner))
            )
        })
}

#[test]
fn a_trait_object_terminal_lowers_to_one_owning_rvalue() {
    let source = format!(
        "{WRAPPERS} func convert(pointer: *raw mut Circle) -> Owner<dyn Shape> {{ make(pointer) }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "convert");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| matches!(rvalue, Rvalue::CoerceUnsized { .. }))
            .count(),
        1,
        "the conversion is one owning rvalue"
    );
    assert!(
        !values
            .iter()
            .any(|(_, rvalue)| matches!(rvalue, Rvalue::MakeTraitObject { .. })),
        "the wrapper conversion is not lowered as a bare pointer coercion"
    );

    let (destination, rvalue) = coerce_statement(&fixture, &hir, body);
    let Rvalue::CoerceUnsized {
        source,
        source_ty,
        target_ty,
    } = rvalue
    else {
        unreachable!();
    };
    let Operand::Move(source_place) = source else {
        panic!("the wrapper source must be moved, got {source:?}");
    };
    let source_local = source_place.local_id().expect("the source is a local");
    assert_eq!(body.local(source_local).ty, *source_ty);
    let destination_local = destination
        .local_id()
        .expect("the conversion writes the return local");
    assert_eq!(body.local(destination_local).ty, *target_ty);
    assert_eq!(fixture.ty_text(&hir, *source_ty), "Owner<Circle>");
    assert_eq!(fixture.ty_text(&hir, *target_ty), "Owner<dyn Shape>");
}
