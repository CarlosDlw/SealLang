//! Compiler-known storage wrappers.
//!
//! `core::mem::ManuallyDrop<T>` is the one nominal type the compiler marks as
//! dropless. These tests cover the recognition gate, the shape contract, the
//! user-package collision, and the `Drop` rejection.

use super::support::{Fixture, PackageSpec};
use crate::Hir;

/// Builds a plan with one `core` file and one application file.
fn fixture_with_core(core: &'static str, app: &'static str) -> Fixture {
    fixture_with_exposed_module("mem", core, app)
}

/// Builds a plan whose `core` package exposes `module`.
fn fixture_with_exposed_module(
    module: &'static str,
    core: &'static str,
    app: &'static str,
) -> Fixture {
    let app_files: &'static [(&'static str, &'static str)] =
        Box::leak(Box::new([("main.sl", app)]));
    let core_files: &'static [(&'static str, &'static str)] =
        Box::leak(Box::new([("mem.sl", core)]));
    let exposed: &'static [&'static str] = Box::leak(Box::new([module]));
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: core_files,
            exposed,
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: app_files,
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
}

/// Returns the aggregate declared with `name`.
fn aggregate(fixture: &Fixture, hir: &Hir, name: &str) -> seal_ty::AdtId {
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no definition named `{name}`"));
    hir.adt(definition)
        .unwrap_or_else(|| panic!("`{name}` reserves no aggregate"))
}

#[test]
fn a_core_wrapper_makes_a_generic_union_field_dropless() {
    let fixture = fixture_with_core(
        "module mem;\npublic struct ManuallyDrop<T> { value: T }",
        "use core::mem::ManuallyDrop;\n\
         union Slot<T> { value: ManuallyDrop<T>, other: () }\n\
         func main() {}",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let wrapper = aggregate(&fixture, &hir, "ManuallyDrop");
    assert!(
        hir.ty_ctxt().adt(wrapper).is_dropless(),
        "the canonical wrapper is marked dropless"
    );
}

#[test]
fn a_user_wrapper_with_the_same_name_is_not_marked() {
    let fixture = Fixture::new(
        "struct ManuallyDrop<T> { value: T }\n\
         union Slot<T> { value: ManuallyDrop<T>, other: () }\n\
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2112", "may run a destructor");
}

#[test]
fn a_core_wrapper_in_another_module_is_not_marked() {
    let fixture = fixture_with_exposed_module(
        "other",
        "module other;\npublic struct ManuallyDrop<T> { value: T }",
        "use core::other::ManuallyDrop;\n\
         union Slot<T> { value: ManuallyDrop<T>, other: () }\n\
         func main() {}",
    );
    let _ = fixture.lower_packages();
    fixture.expect("E2112", "may run a destructor");
}

#[test]
fn a_wrapper_with_the_wrong_shape_is_not_marked() {
    let fixture = fixture_with_core(
        "module mem;\npublic struct ManuallyDrop<T> { first: T, second: u32 }",
        "use core::mem::ManuallyDrop;\n\
         union Slot<T> { value: ManuallyDrop<T>, other: () }\n\
         func main() {}",
    );
    let _ = fixture.lower_packages();
    fixture.expect("E2112", "may run a destructor");
}

#[test]
fn a_dropless_wrapper_cannot_implement_drop() {
    let fixture = fixture_with_core(
        "module mem;\n\
         public struct ManuallyDrop<T> { value: T }\n\
         impl Drop for ManuallyDrop<T> {\n\
           func drop(self: *mut ManuallyDrop<T>) { }\n\
         }",
        "func main() {}",
    );
    let _ = fixture.lower_packages();
    fixture.expect("E2116", "compiler-known dropless wrapper");
}
