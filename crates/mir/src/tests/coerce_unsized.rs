//! MIR lowering and validation for owning-wrapper unsizing.

use seal_ty::{RawPtrKind, TyKind};

use super::support::{Fixture, assignments, function, lower_clean};
use crate::operand::Operand;
use crate::rvalue::Rvalue;
use crate::validate::ValidationError;

const WRAPPERS: &str = "\
struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

func make(value: *mut [i32; 3]) -> Owner<[i32; 3]> {
  Owner { pointer: Ptr { raw: value as *raw mut [i32; 3] }, state: 7 }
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
fn one_call_flows_through_one_owning_rvalue_and_moves_the_source() {
    let source =
        format!("{WRAPPERS} func convert(value: *mut [i32; 3]) -> Owner<[i32]> {{ make(value) }}");
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "convert");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| matches!(rvalue, Rvalue::CoerceUnsized { .. }))
            .count(),
        1,
        "the conversion is one rvalue"
    );
    let calls = values
        .iter()
        .filter(|(_, rvalue)| matches!(rvalue, Rvalue::Call { .. }))
        .count();
    assert_eq!(calls, 1, "the source expression is evaluated once");

    let (destination, rvalue) = coerce_statement(&fixture, &hir, body);
    let Rvalue::CoerceUnsized {
        source,
        source_ty,
        target_ty,
    } = rvalue
    else {
        unreachable!("the selected rvalue is an owning unsizing conversion");
    };
    let Operand::Move(source_place) = source else {
        panic!("the source must be moved into the rebuilt wrapper, got {source:?}");
    };
    let source_local = source_place.local_id().expect("the source is a local");
    assert_eq!(body.local(source_local).ty, *source_ty);
    let destination_local = destination
        .local_id()
        .expect("the conversion writes the return local");
    assert_eq!(body.local(destination_local).ty, *target_ty);
    assert_eq!(fixture.ty_text(&hir, *target_ty), "Owner<[i32]>");
}

#[test]
fn validation_rejects_an_unsized_owning_source() {
    let source =
        format!("{WRAPPERS} func convert(value: *mut [i32; 3]) -> Owner<[i32]> {{ make(value) }}");
    let (fixture, hir, mir) = lower_clean(&source);
    let mut body = function(&fixture, &hir, &mir, "convert").clone();
    let slice = hir
        .ty_ctxt()
        .slice_ty(hir.ty_ctxt().int_ty(seal_ty::IntTy::I32));
    let rvalue = body
        .blocks
        .iter_mut()
        .flat_map(|block| block.statements.iter_mut())
        .find_map(|statement| match &mut statement.kind {
            crate::statement::StatementKind::Assign {
                rvalue: rvalue @ Rvalue::CoerceUnsized { .. },
                ..
            } => Some(rvalue),
            _ => None,
        })
        .expect("the body owns-unsizes");
    let Rvalue::CoerceUnsized { source_ty, .. } = rvalue else {
        unreachable!();
    };
    *source_ty = slice;
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::CoerceUnsizedSourceNotSized { block: body.entry })
    );
}

#[test]
fn validation_rejects_an_unsized_owning_target() {
    let source =
        format!("{WRAPPERS} func convert(value: *mut [i32; 3]) -> Owner<[i32]> {{ make(value) }}");
    let (fixture, hir, mir) = lower_clean(&source);
    let mut body = function(&fixture, &hir, &mir, "convert").clone();
    let slice = hir
        .ty_ctxt()
        .slice_ty(hir.ty_ctxt().int_ty(seal_ty::IntTy::I32));
    let rvalue = body
        .blocks
        .iter_mut()
        .flat_map(|block| block.statements.iter_mut())
        .find_map(|statement| match &mut statement.kind {
            crate::statement::StatementKind::Assign {
                rvalue: rvalue @ Rvalue::CoerceUnsized { .. },
                ..
            } => Some(rvalue),
            _ => None,
        })
        .expect("the body owns-unsizes");
    let Rvalue::CoerceUnsized { target_ty, .. } = rvalue else {
        unreachable!();
    };
    *target_ty = slice;
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::CoerceUnsizedTargetNotSized { block: body.entry })
    );
}

#[test]
fn validation_rejects_a_pair_outside_the_owning_plan() {
    let source =
        format!("{WRAPPERS} func convert(value: *mut [i32; 3]) -> Owner<[i32]> {{ make(value) }}");
    let (fixture, hir, mir) = lower_clean(&source);
    let mut body = function(&fixture, &hir, &mir, "convert").clone();
    let (destination, rvalue) = coerce_statement(&fixture, &hir, &body);
    let destination = destination.clone();
    let Rvalue::CoerceUnsized { target_ty, .. } = rvalue else {
        unreachable!();
    };
    let target = *target_ty;
    let malformed = malformed_target(&hir, target);
    let block = body.entry;
    let Rvalue::CoerceUnsized { target_ty, .. } = body
        .blocks
        .iter_mut()
        .flat_map(|block| block.statements.iter_mut())
        .find_map(|statement| match &mut statement.kind {
            crate::statement::StatementKind::Assign {
                rvalue: rvalue @ Rvalue::CoerceUnsized { .. },
                ..
            } => Some(rvalue),
            _ => None,
        })
        .expect("the body owns-unsizes")
    else {
        unreachable!();
    };
    *target_ty = malformed;
    let destination_local = destination.local_id().expect("the destination is a local");
    body.locals[destination_local].ty = malformed;
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::CoerceUnsizedPlanMissing { block })
    );
}

#[test]
fn a_copy_source_is_copied_not_moved() {
    let source = "\
struct Ptr<T: ?Sized> {\n  raw: *raw mut T,\n}\n\
struct Owner<T: ?Sized> {\n  pointer: Ptr<T>,\n  state: i32,\n}\n\
impl<T: ?Sized> Copy for Ptr<T> {}\n\
impl<T: ?Sized> Copy for Owner<T> {}\n\
impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}\n\
impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}\n\
func convert(value: Owner<[i32; 3]>) -> Owner<[i32]> { value }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "convert");
    let (_, rvalue) = coerce_statement(&fixture, &hir, body);
    let Rvalue::CoerceUnsized { source, .. } = rvalue else {
        unreachable!();
    };
    assert!(
        matches!(source, Operand::Copy(_)),
        "a `Copy` wrapper is copied into the target, got {source:?}"
    );
}

/// Returns `Owner<Ptr<*raw [i32]>>`, which satisfies the wrapper shape but has
/// no unsizing terminal for `Owner<[i32; 3]>`.
fn malformed_target(hir: &seal_hir::Hir, target: seal_ty::TyId) -> seal_ty::TyId {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt {
        adt: owner,
        args: owner_args,
        ..
    } = tcx.kind(target)
    else {
        panic!("the target is an owning wrapper");
    };
    let definition = tcx.adt(owner);
    let field = definition
        .fields
        .first()
        .expect("the owning wrapper has a pointer field");
    let field_ty = tcx.substitute(field.ty, owner_args);
    let TyKind::Adt { adt: pointer, .. } = tcx.kind(field_ty) else {
        panic!("the target wrapper contains a pointer wrapper");
    };
    let int = tcx.int_ty(seal_ty::IntTy::I32);
    let raw = tcx.raw_ptr_ty_with(RawPtrKind::Const, tcx.slice_ty(int));
    let pointer = tcx.adt_ty_with(pointer, tcx.substs(&[raw]));
    tcx.adt_ty_with(owner, tcx.substs(&[pointer]))
}
