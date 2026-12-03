//! The `@host` declaration contract.
//!
//! A host operation is the only way a macro reaches the compiler, so its
//! declaration is checked where it is written: the place (the standard library
//! and nowhere else), the shape (no body, no type parameters), the operation
//! name (one declaration per operation), and the argument (one dotted string).
//! Every fixture here is lowered as a standard-library package unless the test
//! is about the package it appears in.

use seal_def::DefKind;

use crate::tests::support::{Fixture, PackageSpec};

/// Lowers one source file as a standard-library package.
fn lower_stdlib(source: &str) -> Fixture {
    Fixture::from_packages(&[PackageSpec {
        name: "std",
        files: &[("std.sl", source)],
        exposed: &[],
        dependencies: &[],
    }])
    .stdlib(0)
}

/// Lowers one source file as an ordinary package.
fn lower_user(source: &str) -> Fixture {
    Fixture::package(&[("main.sl", source)])
}

#[test]
fn a_declaration_without_a_body_is_accepted_in_the_stdlib() {
    let fixture =
        lower_stdlib("@host(\"token.len\")\npublic func token_len(stream: usize) -> usize;\n");
    let hir = fixture.lower_package();
    fixture.assert_clean();
    let definition = hir
        .host_functions()
        .iter()
        .copied()
        .find(|definition| hir.definitions().get(*definition).kind == DefKind::HostFunction)
        .expect("the declaration is registered as a host operation");
    let host = hir
        .host_function(definition)
        .expect("the operation is recorded");
    assert_eq!(fixture.symbol(host.op), "token.len");
    assert_eq!(host.params.len(), 1);
    assert!(host.ret.is_some());
    assert!(
        hir.body_of(definition).is_none(),
        "a declaration has no body"
    );
}

#[test]
fn a_body_on_a_host_declaration_is_e2300() {
    let fixture = lower_stdlib(
        "@host(\"token.len\")\npublic func token_len(stream: usize) -> usize { return 0; }\n",
    );
    let hir = fixture.lower_package();
    assert_eq!(fixture.codes(), ["E2300"]);
    fixture.expect("E2300", "declared without a body");
    assert!(
        hir.host_functions().is_empty(),
        "a declaration with a body is not registered"
    );
}

#[test]
fn an_outside_stdlib_declaration_is_e2308() {
    let fixture =
        lower_user("@host(\"token.len\")\npublic func token_len(stream: usize) -> usize;\n");
    let hir = fixture.lower_package();
    assert_eq!(fixture.codes(), ["E2308"]);
    fixture.expect("E2308", "only accepted in the standard library");
    assert!(
        hir.host_function(
            hir.definitions()
                .iter_enumerated()
                .find(|(_, data)| data.kind == DefKind::HostFunction)
                .map(|(id, _)| id)
                .expect("the definition is still collected")
        )
        .is_none(),
        "a rejected declaration is not registered as an operation"
    );
}

#[test]
fn a_non_string_argument_is_e2302() {
    let fixture = lower_stdlib("@host(token_len)\npublic func token_len() -> usize;\n");
    let _ = fixture.lower_package();
    assert_eq!(fixture.codes(), ["E2302"]);
    fixture.expect("E2302", "invalid `@host` argument");
}

#[test]
fn two_declarations_with_one_op_is_e2001() {
    let fixture = lower_stdlib(
        "@host(\"token.len\")\npublic func token_len(stream: usize) -> usize;\n\
         @host(\"token.len\")\npublic func again(stream: usize) -> usize;\n",
    );
    let hir = fixture.lower_package();
    assert_eq!(fixture.codes(), ["E2001"]);
    fixture.expect("E2001", "declared twice");
    assert_eq!(
        hir.host_functions().len(),
        1,
        "the second declaration is rejected, not merged"
    );
}
