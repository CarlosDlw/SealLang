//! Tests of the engine's value layer.
//!
//! Every selection is exercised both ways round: the step that fits returns the
//! value inside the aggregate, and the step that does not reports why. A
//! projection the front end should not have produced must never read the wrong
//! field silently, so the failure cases carry weight here.

use seal_def::DefId;
use seal_index::Idx;
use seal_interp::ConstValue;
use seal_mir::PlaceRoot;
use seal_ty::VariantIdx;

use crate::{Path, PathError, Place, ProjectionStep};

fn def(index: usize) -> DefId {
    DefId::from_usize(index)
}

fn field(index: usize, value: ConstValue) -> (DefId, ConstValue) {
    (def(index), value)
}

fn unit() -> ConstValue {
    ConstValue::Unit
}

#[test]
fn an_empty_path_names_the_value_itself() {
    let path = Path::new();
    assert!(path.is_empty());
    assert_eq!(path.get(&unit()).expect("the root"), &unit());
}

#[test]
fn a_tuple_element_is_selected_by_position() {
    let value = ConstValue::Tuple(vec![unit(), ConstValue::Bool(true)]);
    let mut path = Path::new();
    path.push(ProjectionStep::Tuple(1));
    assert_eq!(path.get(&value).expect("element"), &ConstValue::Bool(true));
}

#[test]
fn a_struct_field_is_selected_by_definition() {
    let value = ConstValue::Struct {
        adt: def(0),
        args: seal_ty::SubstsId::from_usize(0),
        fields: vec![field(1, ConstValue::Bool(false)), field(2, unit())],
    };
    let mut path = Path::new();
    path.push(ProjectionStep::Field(def(2)));
    assert_eq!(path.get(&value).expect("field"), &unit());
}

#[test]
fn a_missing_struct_field_is_reported() {
    let value = ConstValue::Struct {
        adt: def(0),
        args: seal_ty::SubstsId::from_usize(0),
        fields: vec![field(1, unit())],
    };
    let mut path = Path::new();
    path.push(ProjectionStep::Field(def(9)));
    assert_eq!(
        path.get(&value).err(),
        Some(PathError::MissingField(def(9)))
    );
}

#[test]
fn a_variant_field_needs_the_matching_variant() {
    let value = ConstValue::Variant {
        adt: def(0),
        variant: VariantIdx::from_usize(1),
        args: seal_ty::SubstsId::from_usize(0),
        fields: vec![field(3, ConstValue::Char('x'))],
    };
    let matching = ProjectionStep::Variant {
        variant: VariantIdx::from_usize(1),
        field: def(3),
    };
    assert_eq!(
        matching.select(&value).expect("field"),
        &ConstValue::Char('x')
    );
    let wrong = ProjectionStep::Variant {
        variant: VariantIdx::from_usize(0),
        field: def(3),
    };
    assert_eq!(
        wrong.select(&value).err(),
        Some(PathError::WrongVariant {
            expected: VariantIdx::from_usize(0),
            found: VariantIdx::from_usize(1),
        })
    );
}

#[test]
fn an_inactive_union_field_is_reported() {
    let value = ConstValue::Union {
        adt: def(0),
        args: seal_ty::SubstsId::from_usize(0),
        field: def(1),
        value: Box::new(unit()),
    };
    assert_eq!(
        ProjectionStep::UnionField(def(2)).select(&value).err(),
        Some(PathError::InactiveUnionField(def(2)))
    );
    assert_eq!(
        ProjectionStep::UnionField(def(1)).select(&value).ok(),
        Some(&unit())
    );
}

#[test]
fn an_array_index_past_the_end_is_reported() {
    let value = ConstValue::Array(vec![unit()]);
    assert_eq!(
        ProjectionStep::Array(1).select(&value).err(),
        Some(PathError::OutOfBounds { index: 1, len: 1 })
    );
}

#[test]
fn a_step_on_the_wrong_shape_names_both_sides() {
    let error = ProjectionStep::Tuple(0)
        .select(&ConstValue::Bool(true))
        .err();
    assert_eq!(
        error,
        Some(PathError::NotAnAggregate {
            step: ProjectionStep::Tuple(0),
            shape: "a boolean",
        })
    );
}

#[test]
fn a_dereference_needs_an_allocation() {
    assert_eq!(
        ProjectionStep::Deref.select(&unit()).err(),
        Some(PathError::DerefNeedsAnAllocation)
    );
}

#[test]
fn a_write_replaces_the_selected_value() {
    let mut value = ConstValue::Tuple(vec![unit(), unit()]);
    let mut path = Path::new();
    path.push(ProjectionStep::Tuple(0));
    path.set(&mut value, ConstValue::Bool(true)).expect("write");
    assert_eq!(
        value,
        ConstValue::Tuple(vec![ConstValue::Bool(true), unit()])
    );
}

#[test]
fn a_place_names_its_root_and_its_steps() {
    let place = Place::new(PlaceRoot::Local(seal_mir::LocalId::from_usize(2)));
    assert!(place.path.is_empty());
    assert!(matches!(place.root, PlaceRoot::Local(_)));
}
