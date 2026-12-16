//! Entry-return resolution.

use seal_def::{DefId, DefKind};

use crate::{EntryReturn, TypeckResults};

use super::support::{Fixture, check_clean, function};

fn entry_return(
    fixture: &Fixture,
    hir: &seal_hir::Hir,
    results: &TypeckResults,
    name: &str,
) -> Option<EntryReturn> {
    let (definition, _) = function(fixture, hir, name);
    crate::check_entry_return(
        hir,
        fixture.dcx(),
        fixture.interner(),
        64,
        results,
        definition,
    )
}

/// Returns the definition of the function named `name`'s parent type, if any.
fn parent_of(hir: &seal_hir::Hir, function: DefId) -> Option<DefId> {
    hir.definitions().get(function).parent
}

#[test]
fn unit_and_i32_entries_take_the_compiler_fast_path() {
    let (fixture, hir, results) = check_clean("func main() -> i32 { 0 }");
    assert_eq!(
        entry_return(&fixture, &hir, &results, "main"),
        Some(EntryReturn::I32)
    );

    let (fixture, hir, results) = check_clean("func main() { }");
    assert_eq!(
        entry_return(&fixture, &hir, &results, "main"),
        Some(EntryReturn::Unit)
    );
    fixture.assert_clean();
}

#[test]
fn an_alias_to_a_fast_path_resolves_identically() {
    let (fixture, hir, results) = check_clean("type Code = i32; func main() -> Code { 0 }");
    assert_eq!(
        entry_return(&fixture, &hir, &results, "main"),
        Some(EntryReturn::I32)
    );

    let (fixture, hir, results) = check_clean("type Nothing = (); func main() -> Nothing { }");
    assert_eq!(
        entry_return(&fixture, &hir, &results, "main"),
        Some(EntryReturn::Unit)
    );
}

#[test]
fn a_local_implementation_resolves_to_its_concrete_method() {
    let (fixture, hir, results) = check_clean(
        "enum Outcome { Failure, Success } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: Outcome) -> i32 { 1 } \
         } \
         func main() -> Outcome { Outcome::Success }",
    );
    let (main, _) = function(&fixture, &hir, "main");
    let converted =
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main)
            .expect("the entry point has a conversion");
    let EntryReturn::Convert(instance) = converted else {
        panic!("expected a conversion instance, got {converted:?}");
    };
    let implementations = hir.trait_impls();
    let implementation = implementations
        .iter()
        .find(|implementation| {
            implementation
                .methods
                .iter()
                .any(|(_, def)| *def == instance.def)
        })
        .expect("the instance names an impl method");
    assert_eq!(
        implementation.trait_ref.trait_def,
        hir.protocol_trait(seal_hir::Protocol::EntryReturn)
    );
    let outcome = parent_of(&hir, instance.def).expect("the method belongs to the type");
    assert_eq!(fixture.symbol(hir.definitions().name(outcome)), "Outcome");
    assert_eq!(
        hir.ty_ctxt()
            .display_with(implementation.trait_ref.self_ty, fixture.interner())
            .to_string(),
        "Outcome"
    );
    assert_eq!(hir.definitions().kind(instance.def), DefKind::Function);
    fixture.assert_clean();
}

#[test]
fn a_generic_implementation_resolves_at_the_concrete_arguments() {
    let (fixture, hir, results) = check_clean(
        "struct Wrapper<T> { value: T } \
         impl<T> EntryReturn for Wrapper<T> { \
             func into_exit_code(self: Wrapper<T>) -> i32 { 2 } \
         } \
         func main() -> Wrapper<i32> { Wrapper { value: 0 } }",
    );
    let (main, _) = function(&fixture, &hir, "main");
    let converted =
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main)
            .expect("the entry point has a conversion");
    let EntryReturn::Convert(instance) = converted else {
        panic!("expected a conversion instance, got {converted:?}");
    };
    let wrapper = parent_of(&hir, instance.def).expect("the method belongs to the type");
    assert_eq!(fixture.symbol(hir.definitions().name(wrapper)), "Wrapper");
    assert!(
        hir.ty_ctxt()
            .substs_args(instance.args)
            .contains(&seal_ty::GenericArg::Type(
                hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)
            )),
        "the instance is specialized at `i32`"
    );
    fixture.assert_clean();
}

#[test]
fn a_generic_fallible_enum_resolves_through_its_implementation() {
    // The standard library supplies this exact implementation for `Result`;
    // the driver-level acceptance run exercises that one, and this fixture
    // proves the query selects a generic impl at the entry point's arguments.
    let (fixture, hir, results) = check_clean(
        "enum Result<T, E> { Ok(T), Err(E) } \
         impl<T, E> EntryReturn for Result<T, E> { \
             func into_exit_code(self: Result<T, E>) -> i32 { 0 } \
         } \
         func main() -> Result<(), i32> { Result::Ok(()) }",
    );
    let (main, _) = function(&fixture, &hir, "main");
    let converted =
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main)
            .expect("the entry point has a conversion");
    let EntryReturn::Convert(instance) = converted else {
        panic!("expected a conversion instance, got {converted:?}");
    };
    let result = parent_of(&hir, instance.def).expect("the method belongs to the type");
    assert_eq!(fixture.symbol(hir.definitions().name(result)), "Result");
    let args = hir.ty_ctxt().substs_args(instance.args);
    assert!(args.contains(&seal_ty::GenericArg::Type(hir.ty_ctxt().unit_ty())));
    assert!(args.contains(&seal_ty::GenericArg::Type(
        hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)
    )));
    fixture.assert_clean();
}

#[test]
fn a_type_without_an_implementation_is_rejected_at_the_definition() {
    let fixture =
        Fixture::new("enum Outcome { Failure } func main() -> Outcome { Outcome::Failure }");
    let (hir, results) = fixture.check(64);
    let (main, _) = function(&fixture, &hir, "main");
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main),
        None
    );
    fixture.expect("E6001", "invalid entry point");
    fixture.expect_label("E6001", "`Outcome` does not implement `EntryReturn`");
    fixture.expect_help("E6001", "implement `EntryReturn` for this type");
}

#[test]
fn a_primitive_without_a_conversion_names_the_accepted_forms() {
    let fixture = Fixture::new("func main() -> bool { true }");
    let (hir, results) = fixture.check(64);
    let (main, _) = function(&fixture, &hir, "main");
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main),
        None
    );
    fixture.expect_label("E6001", "this entry point returns `bool`");
    fixture.expect_help("E6001", "use a local type that implements `EntryReturn`");
}

#[test]
fn an_overlapping_implementation_is_reported_as_ambiguous() {
    let fixture = Fixture::new(
        "enum Outcome { Failure } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: Outcome) -> i32 { 0 } \
         } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: Outcome) -> i32 { 1 } \
         } \
         func main() -> Outcome { Outcome::Failure }",
    );
    let (hir, results) = fixture.check(64);
    let (main, _) = function(&fixture, &hir, "main");
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main),
        None
    );
    fixture.expect_help("E6001", "ambiguous");
}

#[test]
fn a_self_dependent_implementation_is_reported_as_recursive() {
    let fixture = Fixture::new(
        "enum Outcome { Failure } \
         impl<T> EntryReturn for T where T: EntryReturn { \
             func into_exit_code(self: T) -> i32 { 0 } \
         } \
         func main() -> Outcome { Outcome::Failure }",
    );
    let (hir, results) = fixture.check(64);
    let (main, _) = function(&fixture, &hir, "main");
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main),
        None
    );
    fixture.expect_help("E6001", "depends on itself");
}

#[test]
fn an_already_errored_return_type_does_not_repeat_the_diagnostic() {
    let fixture = Fixture::new("func main() -> Missing { panic(\"unreachable\") }");
    let (hir, results) = fixture.check(64);
    let (main, _) = function(&fixture, &hir, "main");
    let codes_before = fixture.codes();
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, main),
        None
    );
    assert_eq!(fixture.codes(), codes_before);
}

#[test]
fn a_non_function_definition_has_no_entry_contract() {
    let (fixture, hir, results) = check_clean("struct Point { x: i32 }");
    let point = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Struct)
        .map(|(definition, _)| definition)
        .expect("Point is registered");
    assert_eq!(
        crate::check_entry_return(&hir, fixture.dcx(), fixture.interner(), 64, &results, point),
        None
    );
}
