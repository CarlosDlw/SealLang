//! MIR lowering and structural validation for `raw_view`.

use seal_index::Idx;
use seal_ty::{RefKind, UintTy};

use crate::{BasicBlockId, Projection, Rvalue, StatementKind, ValidationError};

use super::support::{function, lower_clean, ty_text};

const THIN_VIEWS: &str = "\
func shared(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }
func exclusive(pointer: *raw mut i32) -> *mut i32 { unsafe { raw_view(pointer) } }
";

fn raw_view_mut(body: &mut crate::body::Body) -> &mut Rvalue {
    body.blocks
        .iter_mut()
        .flat_map(|block| block.statements.iter_mut())
        .find_map(|statement| match &mut statement.kind {
            StatementKind::Assign {
                rvalue: rvalue @ Rvalue::RawView { .. },
                ..
            } => Some(rvalue),
            _ => None,
        })
        .expect("the body builds a raw view")
}

fn raw_view(body: &crate::body::Body) -> Option<(&Rvalue, usize)> {
    for (index, block) in body.blocks.iter().enumerate() {
        for statement in &block.statements {
            let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                continue;
            };
            if matches!(rvalue, Rvalue::RawView { .. }) {
                return Some((rvalue, index));
            }
        }
    }
    None
}

#[test]
fn a_raw_view_copies_the_source_representation() {
    let (fixture, hir, mir) = lower_clean(THIN_VIEWS);
    for (name, expected, expected_kind) in [
        ("shared", "*i32", RefKind::Shared),
        ("exclusive", "*mut i32", RefKind::Exclusive),
    ] {
        let body = function(&fixture, &hir, &mir, name);
        let Some((
            Rvalue::RawView {
                source,
                place,
                kind,
                ty,
            },
            _,
        )) = raw_view(body)
        else {
            panic!("`{name}` did not lower to a raw view");
        };
        assert_eq!(ty_text(&hir, *ty), expected);
        assert_eq!(*kind, expected_kind);
        let source_place = source.place().expect("the source is a place");
        assert_eq!(source_place.clone().raw_deref(), *place);
        assert_eq!(place.projections().last(), Some(&Projection::RawDeref));
    }
}

#[test]
fn a_raw_view_loan_place_must_be_a_raw_deref() {
    let (fixture, hir, mir) = lower_clean(THIN_VIEWS);
    let mut body = function(&fixture, &hir, &mir, "shared").clone();
    let block = raw_view(&body).expect("the body builds a view").1;
    let block = BasicBlockId::from_usize(block);
    let Rvalue::RawView { place, .. } = raw_view_mut(&mut body) else {
        unreachable!();
    };
    place.projections.pop();
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::RawViewPlaceNotRawDeref { block })
    );
}

#[test]
fn a_raw_view_source_and_target_must_agree() {
    let (fixture, hir, mir) = lower_clean(THIN_VIEWS);
    let mut body = function(&fixture, &hir, &mir, "shared").clone();
    let block = raw_view(&body).expect("the body builds a view").1;
    let block = BasicBlockId::from_usize(block);
    {
        let Rvalue::RawView { kind, .. } = raw_view_mut(&mut body) else {
            unreachable!();
        };
        *kind = RefKind::Exclusive;
    }
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::RawViewKindMismatch { block })
    );

    {
        let Rvalue::RawView { kind, ty, .. } = raw_view_mut(&mut body) else {
            unreachable!();
        };
        *kind = RefKind::Shared;
        let byte = hir.ty_ctxt().uint_ty(UintTy::U8);
        *ty = hir.ty_ctxt().ref_ty_with(RefKind::Shared, byte);
    }
    assert_eq!(
        body.validate_with(&hir),
        Err(ValidationError::RawViewPointeeMismatch { block })
    );
}
