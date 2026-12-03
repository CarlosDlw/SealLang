//! The shape of a value: what it keeps, and what it refuses to keep.

use seal_def::DefId;
use seal_index::IndexVec;
use seal_ty::{RefKind, SubstsId, TraitRef, TyId};

use crate::{
    AllocId, AllocSource, Allocations, ConstAllocation, ConstPointer, ConstValue, StaticData,
    TraitObjectKey,
};

fn ty(index: u32) -> TyId {
    TyId::from_u32(index).expect("a representable type index")
}

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("a representable definition index")
}

fn substs(index: u32) -> SubstsId {
    SubstsId::from_u32(index).expect("a representable substitution index")
}

fn alloc(index: u32) -> AllocId {
    AllocId::from_u32(index).expect("a representable allocation index")
}

fn trait_ref() -> TraitRef {
    TraitRef::new(def(7), ty(8), substs(9))
}

fn integer(bits: u128) -> ConstValue {
    ConstValue::Int { bits, ty: ty(1) }
}

#[test]
fn a_scalar_round_trips_through_an_allocation() {
    let allocation = ConstAllocation {
        ty: ty(1),
        value: integer(0xff),
        mutable: false,
        source: AllocSource::Const(def(2)),
    };
    let mut allocations: Allocations = IndexVec::new();
    let id = allocations.push(allocation.clone());
    assert_eq!(id.index(), 0, "the first allocation is slot zero");
    assert_eq!(allocations[id], allocation);
    assert_eq!(allocations[id].value, integer(0xff));
    let data = StaticData {
        def: def(2),
        ty: ty(1),
        mutable: false,
        alloc: id,
    };
    assert_eq!(data.alloc, allocations.iter_enumerated().next().unwrap().0);
}

#[test]
fn an_array_of_zero_sized_values_keeps_its_elements() {
    // Renamed from `an_array_of_zero_sized_values_has_one_byte`: a byte size is
    // `seal-layout`'s answer, and this crate deliberately owns no layouts. What
    // the shared core must keep is the element list, because a zero-sized element
    // still has an identity the interpreter reads.
    let elements = vec![ConstValue::Unit, ConstValue::Unit, ConstValue::Unit];
    let array = ConstValue::Array(elements);
    match &array {
        ConstValue::Array(elements) => assert_eq!(elements.len(), 3),
        other => panic!("expected an array, found {other:?}"),
    }
    assert_eq!(array, ConstValue::Array(vec![ConstValue::Unit; 3]));
}

#[test]
fn a_reference_keeps_its_provenance() {
    let reference = ConstValue::Ref {
        target: alloc(4),
        offset: 8,
        pointee: ty(3),
        kind: RefKind::Exclusive,
    };
    let cloned = reference.clone();
    assert_eq!(cloned, reference);
    match cloned {
        ConstValue::Ref {
            target,
            offset,
            pointee,
            kind,
        } => {
            assert_eq!(target, alloc(4));
            assert_eq!(offset, 8);
            assert_eq!(pointee, ty(3));
            assert_eq!(kind, RefKind::Exclusive);
        }
        other => panic!("expected a reference, found {other:?}"),
    }
}

#[test]
fn a_raw_pointer_keeps_its_provenance() {
    let pointer = ConstValue::RawPtr {
        target: alloc(5),
        offset: 16,
        pointee: ty(2),
        mutable: true,
    };
    match pointer.clone() {
        ConstValue::RawPtr {
            target,
            offset,
            pointee,
            mutable,
        } => {
            assert_eq!(target, alloc(5));
            assert_eq!(offset, 16);
            assert_eq!(pointee, ty(2));
            assert!(mutable);
        }
        other => panic!("expected a raw pointer, found {other:?}"),
    }
}

#[test]
fn a_trait_object_keeps_its_vtable_key() {
    let key = TraitObjectKey {
        concrete: ty(1),
        trait_ref: trait_ref(),
    };
    assert_eq!(key.concrete, ty(1));
    assert_eq!(key.trait_ref, trait_ref());
    let value = ConstValue::Dyn {
        data: alloc(2),
        data_offset: 4,
        concrete: key.concrete,
        trait_ref: key.trait_ref,
    };
    match value {
        ConstValue::Dyn {
            data,
            data_offset,
            concrete,
            trait_ref: recorded,
        } => {
            assert_eq!(data, alloc(2));
            assert_eq!(data_offset, 4);
            assert_eq!(concrete, key.concrete);
            assert_eq!(recorded, key.trait_ref);
        }
        other => panic!("expected a trait object, found {other:?}"),
    }
}

#[test]
fn a_union_value_keeps_its_active_member() {
    // Renamed from `a_union_value_keeps_every_field`: the value model stores the
    // active member and nothing else, because the inactive bytes were never
    // written with a value of their type.
    let value = ConstValue::Union {
        adt: def(3),
        args: substs(4),
        field: def(5),
        value: Box::new(integer(9)),
    };
    match &value {
        ConstValue::Union { field, value, .. } => {
            assert_eq!(*field, def(5));
            assert_eq!(**value, integer(9));
        }
        other => panic!("expected a union, found {other:?}"),
    }
    let other_member = ConstValue::Union {
        adt: def(3),
        args: substs(4),
        field: def(6),
        value: Box::new(integer(9)),
    };
    assert_ne!(value, other_member, "the active member is part of identity");
}

#[test]
fn a_pointer_is_an_allocation_and_an_offset() {
    let pointer = ConstValue::RawPtr {
        target: alloc(1),
        offset: 2,
        pointee: ty(3),
        mutable: false,
    };
    let ConstValue::RawPtr {
        target,
        offset,
        pointee,
        ..
    } = pointer
    else {
        panic!("expected a raw pointer");
    };
    let resolved = ConstPointer {
        alloc: target,
        offset,
        ty: pointee,
    };
    assert_eq!(resolved.alloc, alloc(1));
    assert_eq!(resolved.offset, 2);
    assert_eq!(resolved.ty, ty(3));
}

#[test]
fn value_equality_is_structural() {
    let first = ConstValue::Struct {
        adt: def(1),
        args: substs(2),
        fields: vec![(def(3), integer(4)), (def(5), ConstValue::Bool(true))],
    };
    let second = ConstValue::Struct {
        adt: def(1),
        args: substs(2),
        fields: vec![(def(3), integer(4)), (def(5), ConstValue::Bool(true))],
    };
    assert_eq!(first, second);
    let changed = ConstValue::Struct {
        adt: def(1),
        args: substs(2),
        fields: vec![(def(3), integer(5)), (def(5), ConstValue::Bool(true))],
    };
    assert_ne!(first, changed);
}

#[test]
fn an_allocation_round_trips_through_clone() {
    let allocation = ConstAllocation {
        ty: ty(4),
        value: ConstValue::Tuple(vec![integer(1), ConstValue::Char('é')]),
        mutable: true,
        source: AllocSource::Promoted {
            owner: def(5),
            index: 2,
        },
    };
    let cloned = allocation.clone();
    assert_eq!(cloned, allocation);
    assert_eq!(
        cloned.source,
        AllocSource::Promoted {
            owner: def(5),
            index: 2
        }
    );
}

#[test]
fn debug_output_is_stable_across_runs() {
    let build = || {
        format!(
            "{:?}",
            ConstValue::Slice {
                target: alloc(6),
                offset: 12,
                length: 3,
                element: ty(7),
            }
        )
    };
    assert_eq!(build(), build());
    assert!(build().contains("Slice"));
}
