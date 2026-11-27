//! `CoerceUnsized` installation, reservation, and impl-shape validation.

use crate::CfgEnvironment;
use crate::tests::support::{Fixture, lower_clean};

const PTR: &str = "\
struct Ptr<T: ?Sized> {
  value: *raw mut T,
}
";

#[test]
fn the_builtin_trait_is_installed_once() {
    let (fixture, hir) = lower_clean("struct Ptr<T: ?Sized> { value: *raw mut T }");
    let trait_def = hir.coerce_unsized_trait();
    assert!(hir.is_coerce_unsized_trait(trait_def));
    assert!(hir.is_builtin_def(trait_def));
    fixture.assert_clean();
}

#[test]
fn the_name_coerce_unsized_is_reserved() {
    let fixture = Fixture::new("trait CoerceUnsized<Target> {}");
    let _ = fixture.lower();
    fixture.expect("E2066", "reserved");
}

#[test]
fn a_missing_target_argument_is_reported() {
    let source = format!("{PTR} impl CoerceUnsized for Ptr<[i32; 3]> {{}}");
    let fixture = Fixture::new(&source);
    let _ = fixture.lower();
    fixture.expect("E2052", "expected 1 type argument(s)");
}

#[test]
fn an_extra_target_argument_is_reported() {
    let source = format!("{PTR} impl CoerceUnsized<[i32], [i32]> for Ptr<[i32; 3]> {{}}");
    let fixture = Fixture::new(&source);
    let _ = fixture.lower();
    fixture.expect("E2052", "expected 1 type argument(s)");
}

#[test]
fn a_valid_pointer_wrapper_implementation_is_accepted() {
    let source = format!("{PTR} impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {{}}");
    let (fixture, hir) = lower_clean(&source);
    assert_eq!(hir.trait_impls().len(), 1);
    fixture.assert_clean();
}

#[test]
fn a_different_struct_definition_is_rejected() {
    let source = format!(
        "{PTR} struct Other<T: ?Sized> {{ value: *raw mut T }} \
         impl<T: ?Sized, U: ?Sized> CoerceUnsized<Other<U>> for Ptr<T> {{}}"
    );
    let fixture = Fixture::new(&source);
    let _ = fixture.lower();
    fixture.expect("E3135", "same struct definition");
}

#[test]
fn only_a_struct_can_opt_into_owning_unsizing() {
    let enum_source = "\
        enum Slot<T> { Value(T) }\n\
        impl<T, U> CoerceUnsized<Slot<U>> for Slot<T> {}";
    let fixture = Fixture::new(enum_source);
    let _ = fixture.lower();
    fixture.expect(
        "E3135",
        "source of a `CoerceUnsized` implementation must be a struct",
    );

    let union_source = "\
        union Slot { value: *raw mut [i32; 3] }\n\
        impl CoerceUnsized<Slot> for Slot {}";
    let fixture = Fixture::new(union_source);
    let _ = fixture.lower();
    fixture.expect(
        "E3135",
        "source of a `CoerceUnsized` implementation must be a struct",
    );

    for source in [
        "impl CoerceUnsized<[i32; 3]> for [i32; 3] {}",
        "impl CoerceUnsized<(i32, i32)> for (i32, i32) {}",
    ] {
        let fixture = Fixture::new(source);
        let _ = fixture.lower();
        fixture.expect(
            "E3135",
            "source of a `CoerceUnsized` implementation must be a struct",
        );
    }
}

#[test]
fn two_changed_fields_are_rejected() {
    let source = "\
        struct Two<T: ?Sized> {\n  shared: *T,\n  owned: *raw mut T,\n}\n\
        impl<T: ?Sized, U: ?Sized> CoerceUnsized<Two<U>> for Two<T> {}";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect("E3135", "exactly one field");
}

#[test]
fn an_unsized_wrapper_is_rejected() {
    let source = "\
        struct Tail<T: ?Sized> {\n  value: T,\n}\n\
        impl<T: ?Sized, U: ?Sized> CoerceUnsized<Tail<U>> for Tail<T> {}";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect("E3135", "must be sized");
}

#[test]
fn an_unsized_target_wrapper_is_rejected() {
    let source = "\
        struct Tail<T: ?Sized> {\n  value: T,\n}\n\
        impl CoerceUnsized<Tail<[i32]>> for Tail<[i32; 3]> {}";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect(
        "E3135",
        "target of a `CoerceUnsized` implementation must be sized",
    );
}

#[test]
fn a_pointer_kind_mismatch_is_rejected_with_its_cause() {
    let source = "\
        struct Slot<T> {\n  value: T,\n}\n\
        impl CoerceUnsized<Slot<*raw [i32]>> for Slot<*raw mut [i32; 3]> {}";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect("E3135", "changes the pointer kind");
}

#[test]
fn a_non_pointer_changed_field_is_rejected() {
    let source = "\
        struct Pair<T> {\n  first: T,\n  second: i32,\n}\n\
        impl<T, U> CoerceUnsized<Pair<U>> for Pair<T> {}";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect("E3135", "not an owned pointer conversion");
}

#[test]
fn an_inactive_implementation_is_not_validated() {
    let source = format!(
        "{PTR} struct Other<T: ?Sized> {{ value: *raw mut T }} \
         @cfg(feature(\"never\")) \
         impl<T: ?Sized, U: ?Sized> CoerceUnsized<Other<U>> for Ptr<T> {{}} \
         func main() {{}}"
    );
    let fixture = Fixture::package(&[("main.sl", source.as_str())]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    assert!(hir.trait_impls().is_empty());
}
