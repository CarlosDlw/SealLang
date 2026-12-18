use std::collections::BTreeSet;

use crate::{
    IntrinsicOp, MethodDomain, MethodFamily, MethodOwner, PrimitiveShape, ReturnKind, find,
    find_for, method_applies, methods, methods_of,
};

fn shape(owner: MethodOwner, bits: u16, pointer_sized: bool) -> PrimitiveShape {
    PrimitiveShape::new(owner, bits, pointer_sized)
}

#[test]
fn names_are_unique_within_each_owner() {
    for owner in [
        MethodOwner::Int,
        MethodOwner::Uint,
        MethodOwner::Float,
        MethodOwner::Bool,
        MethodOwner::Char,
        MethodOwner::Array,
        MethodOwner::Slice,
        MethodOwner::Str,
        MethodOwner::RawPtr,
    ] {
        let mut names = BTreeSet::new();
        for (_, method) in methods_of(owner) {
            assert!(
                names.insert(method.name),
                "duplicate {owner:?}.{}",
                method.name
            );
        }
    }
}

#[test]
fn lookup_returns_the_catalog_entry() {
    let id = find(MethodOwner::Slice, "reverse").expect("slice reverse exists");
    assert_eq!(id.def().name, "reverse");
    assert_eq!(id.def().intrinsic, IntrinsicOp::Reverse);
}

#[test]
fn fill_requires_copy_elements_on_sequences() {
    for owner in [MethodOwner::Array, MethodOwner::Slice] {
        let id = find(owner, "fill").expect("fill exists");
        assert!(id.def().requires_copy_element);
    }
}

#[test]
fn every_catalog_entry_is_reachable_by_owner_and_name() {
    for (id, method) in methods() {
        assert_eq!(
            find(method.owner, method.name).map(|found| found.def().name),
            Some(method.name)
        );
        assert_eq!(id.def(), method);
    }
    for family in MethodFamily::ALL {
        for (expected, (id, _)) in methods()
            .filter(|(id, _)| id.family() == family)
            .enumerate()
        {
            assert_eq!(id.family(), family);
            assert_eq!(id.index(), expected);
        }
    }
}

#[test]
fn domains_restrict_pointer_sized_and_fixed_width_receivers() {
    let fixed = MethodDomain::FixedWidths(&[8, 16]);
    assert!(fixed.applies(shape(MethodOwner::Uint, 8, false)));
    assert!(!fixed.applies(shape(MethodOwner::Uint, 32, false)));
    assert!(!fixed.applies(shape(MethodOwner::Uint, 64, true)));

    let at_most = MethodDomain::FixedWidthAtMost(64);
    assert!(at_most.applies(shape(MethodOwner::Uint, 64, false)));
    assert!(!at_most.applies(shape(MethodOwner::Uint, 128, false)));
    assert!(!at_most.applies(shape(MethodOwner::Uint, 64, true)));

    let u8_only = MethodDomain::U8Only;
    assert!(u8_only.applies(shape(MethodOwner::Uint, 8, false)));
    assert!(!u8_only.applies(shape(MethodOwner::Uint, 16, false)));
    assert!(!u8_only.applies(shape(MethodOwner::Int, 8, false)));
    assert!(!u8_only.applies(shape(MethodOwner::Uint, 8, true)));
}

#[test]
fn ascii_methods_are_absent_on_wider_integers() {
    let u8_id = find_for(
        MethodOwner::Uint,
        "is_ascii_uppercase",
        shape(MethodOwner::Uint, 8, false),
    )
    .expect("u8 has ASCII predicates");
    assert_eq!(u8_id.def().intrinsic, IntrinsicOp::IntIsAsciiUppercase);
    assert!(
        find_for(
            MethodOwner::Uint,
            "is_ascii_uppercase",
            shape(MethodOwner::Uint, 16, false)
        )
        .is_none()
    );
    assert!(
        find_for(
            MethodOwner::Uint,
            "is_ascii_uppercase",
            shape(MethodOwner::Uint, 64, true)
        )
        .is_none()
    );
    assert!(
        find_for(
            MethodOwner::Uint,
            "make_ascii_uppercase",
            shape(MethodOwner::Uint, 8, false)
        )
        .is_some()
    );
    assert!(
        find_for(
            MethodOwner::Uint,
            "as_ascii_unchecked",
            shape(MethodOwner::Uint, 8, false)
        )
        .is_some()
    );
}

#[test]
fn representative_descriptors_match_their_contracts() {
    let overflowing = find(MethodOwner::Uint, "overflowing_add").expect("overflowing_add exists");
    assert_eq!(
        overflowing.def().ret,
        ReturnKind::Tuple(&[ReturnKind::Same, ReturnKind::Bool])
    );
    let to_bytes = find(MethodOwner::Uint, "to_be_bytes").expect("to_be_bytes exists");
    assert_eq!(to_bytes.def().ret, ReturnKind::ByteArray);
    let from_bytes = find(MethodOwner::Uint, "from_be_bytes").expect("from_be_bytes exists");
    assert_eq!(from_bytes.def().params.len(), 1);
    let cast = find(MethodOwner::Uint, "cast_signed").expect("cast_signed exists");
    assert_eq!(cast.def().ret, ReturnKind::SignedSame);
    let ascii = find(MethodOwner::Uint, "as_ascii_unchecked").expect("as_ascii_unchecked exists");
    assert!(ascii.def().unsafe_op);
    let make =
        find(MethodOwner::Uint, "make_ascii_uppercase").expect("make_ascii_uppercase exists");
    assert!(make.def().is_mutating());
    let widened = find(MethodOwner::Uint, "widening_mul").expect("widening_mul exists");
    assert_eq!(widened.def().ret, ReturnKind::WidenedSame);
    for bits in [8u16, 16, 32, 64] {
        assert!(
            method_applies(widened.def(), shape(MethodOwner::Uint, bits, false)),
            "u{bits} has widening_mul"
        );
    }
    assert!(!method_applies(
        widened.def(),
        shape(MethodOwner::Uint, 128, false)
    ));
    assert!(!method_applies(
        widened.def(),
        shape(MethodOwner::Uint, 64, true)
    ));
}

#[test]
fn every_descriptor_is_valid_for_its_owner() {
    for (id, method) in methods() {
        assert!(
            method_applies(method, shape(method.owner, 8, false))
                || method.domain != MethodDomain::Any
        );
        match method.ret {
            ReturnKind::ByteArray => {
                assert!(
                    matches!(method.owner, MethodOwner::Int | MethodOwner::Uint),
                    "{id:?} byte array owner"
                );
            }
            ReturnKind::Tuple(elements) => {
                for element in elements {
                    assert!(
                        matches!(
                            element,
                            ReturnKind::Same
                                | ReturnKind::SignedSame
                                | ReturnKind::UnsignedSame
                                | ReturnKind::Bool
                                | ReturnKind::U32
                                | ReturnKind::Usize
                        ),
                        "{id:?} tuple element {element:?}"
                    );
                }
            }
            _ => {}
        }
    }
}

#[test]
fn inventory_names_every_implemented_family_method() {
    let expected = [
        (MethodOwner::Int, "abs"),
        (MethodOwner::Int, "overflowing_add"),
        (MethodOwner::Int, "to_be_bytes"),
        (MethodOwner::Int, "from_be_bytes"),
        (MethodOwner::Int, "cast_signed"),
        (MethodOwner::Uint, "overflowing_add"),
        (MethodOwner::Uint, "to_be_bytes"),
        (MethodOwner::Uint, "from_be_bytes"),
        (MethodOwner::Uint, "cast_signed"),
        (MethodOwner::Uint, "is_ascii_uppercase"),
        (MethodOwner::Uint, "make_ascii_uppercase"),
        (MethodOwner::Uint, "as_ascii_unchecked"),
        (MethodOwner::Uint, "widening_mul"),
        (MethodOwner::Float, "to_bits"),
        (MethodOwner::Bool, "toggle"),
        (MethodOwner::Char, "to_ascii_uppercase"),
        (MethodOwner::Array, "fill"),
        (MethodOwner::Slice, "as_str_unchecked"),
        (MethodOwner::Str, "char_at"),
        (MethodOwner::RawPtr, "read"),
    ];
    for (owner, name) in expected {
        assert!(find(owner, name).is_some(), "missing {owner:?}.{name}");
    }
    let families: BTreeSet<MethodFamily> = methods().map(|(id, _)| id.family()).collect();
    assert_eq!(families.len(), MethodFamily::ALL.len());
    assert!(
        MethodFamily::ALL
            .iter()
            .all(|family| families.contains(family))
    );
}
