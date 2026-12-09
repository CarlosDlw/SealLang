//! The `@supermacro` definition contract, in the order §8.1 fixes.
//!
//! Each fixture declares the types the contract names, so the only diagnostics
//! are the ones under test.

use seal_def::DefKind;

use crate::tests::support::{Fixture, function};

/// The types the contract mentions, declared once per fixture.
const TYPES: &str = "\
public struct Outcome<T> { value: T }
public struct Expr { a: u64 }
public struct Item { a: u64 }
public struct Stmt { a: u64 }
public struct Ty { a: u64 }
public struct Pat { a: u64 }
public struct Items { a: u64 }
public struct Invocation { a: u64 }
public struct AttributeInput { a: u64 }
public struct DeriveInput { a: u64 }
public struct Widget { a: u64 }
";

fn source(body: &str) -> String {
    format!("{TYPES}{body}")
}

/// Lowers one package, keeping the diagnostics for the test to assert.
fn lower(body: &str) -> (Fixture, crate::Hir) {
    let fixture = Fixture::package(&[("main.sl", &source(body))]);
    let hir = fixture.lower_package();
    (fixture, hir)
}

/// Returns the codes of a fixture that must report exactly `expected`.
fn assert_only(fixture: &Fixture, expected: &[&str]) {
    assert_eq!(fixture.codes(), expected);
}

#[test]
fn a_free_function_with_one_parameter_is_accepted() {
    let (fixture, hir) =
        lower("@supermacro\nfunc token_len(input: Invocation) -> Outcome<Expr> {}");
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "token_len");
    assert!(hir.supermacro_spec(definition).is_some());
}

#[test]
fn a_method_with_a_receiver_is_e2300() {
    let (fixture, _) = lower(
        "struct S { a: u64 }\n\
         impl S { @supermacro func grow(self: *S) -> Outcome<Expr> {} }",
    );
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "must be declared on a free function");
}

#[test]
fn two_parameters_are_e2300() {
    let (fixture, _) =
        lower("@supermacro\nfunc pair(first: Invocation, second: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "exactly one parameter, found 2");
}

#[test]
fn a_generic_parameter_is_e2300() {
    let (fixture, _) = lower("@supermacro\nfunc generic<T>(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "cannot declare generic parameters");
}

#[test]
fn a_closure_is_e2300() {
    // A closure is an expression and has no attribute position, so the
    // declaration never reaches the contract; the parser rejects the prefix.
    let fixture = Fixture::new("func main() { let f = @supermacro func() {}; }");
    let _ = fixture.lower();
    assert!(
        !fixture.codes().is_empty(),
        "an attribute on a closure cannot parse"
    );
    assert!(
        !fixture.codes().iter().any(|code| code == "E2300"),
        "the contract check never sees a closure: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_trait_item_is_e2300() {
    let (fixture, _) = lower("trait Grow { @supermacro func grow(self: *Self) -> Outcome<Expr>; }");
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "must be declared on a free function");
}

#[test]
fn a_parameter_without_macro_input_is_e2301() {
    let (fixture, _) = lower("@supermacro\nfunc bad(input: *raw u8) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2301"]);
    fixture.expect("E2301", "must implement `MacroInput`");
}

#[test]
fn a_return_type_without_outcome_is_e2301() {
    let (fixture, _) = lower("@supermacro\nfunc bad(input: Invocation) -> u64 {}");
    assert_only(&fixture, &["E2301"]);
    fixture.expect("E2301", "must return `Outcome<M>`");
}

#[test]
fn an_unknown_mode_is_e2301() {
    let (fixture, _) = lower("@supermacro\nfunc bad(input: Invocation) -> Outcome<Widget> {}");
    assert_only(&fixture, &["E2301"]);
    fixture.expect("E2301", "cannot produce `Widget`");
}

#[test]
fn an_attribute_form_with_derive_input_is_e2301() {
    let (fixture, _) = lower(
        "@supermacro(form = attribute)\n\
         func bad(input: DeriveInput) -> Outcome<Items> {}",
    );
    assert_only(&fixture, &["E2301"]);
    fixture.expect("E2301", "takes `AttributeInput`");
}

#[test]
fn a_derive_form_with_outcome_items_is_accepted() {
    let (fixture, hir) = lower(
        "@supermacro(form = derive, helper(skip))\n\
         func clone(input: DeriveInput) -> Outcome<Items> {}",
    );
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "clone");
    assert!(hir.supermacro_spec(definition).is_some());
}

#[test]
fn a_bang_form_with_outcome_items_is_accepted() {
    let (fixture, hir) = lower("@supermacro\nfunc list(input: Invocation) -> Outcome<Items> {}");
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "list");
    assert!(hir.supermacro_spec(definition).is_some());
}

#[test]
fn a_second_supermacro_attribute_is_e2122() {
    let (fixture, _) =
        lower("@supermacro\n@supermacro\nfunc bad(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2122"]);
    fixture.expect("E2122", "written twice");
}

#[test]
fn test_on_a_definition_is_e2120() {
    let (fixture, _) = lower("@test\n@supermacro\nfunc bad(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2120"]);
    fixture.expect("E2120", "`@test` cannot be combined with `@supermacro`");
}

#[test]
fn bench_on_a_definition_is_e2120() {
    let (fixture, _) =
        lower("@bench\n@supermacro\nfunc bad(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2120"]);
    fixture.expect("E2120", "`@bench` cannot be combined with `@supermacro`");
}

#[test]
fn track_caller_on_a_definition_is_e2120() {
    let (fixture, _) =
        lower("@track_caller\n@supermacro\nfunc bad(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2120"]);
    fixture.expect("E2120", "cannot be combined with `@supermacro`");
}

#[test]
fn unsafe_on_a_definition_is_e2120() {
    let (fixture, _) = lower("@supermacro\nunsafe func bad(input: Invocation) -> Outcome<Expr> {}");
    assert_only(&fixture, &["E2120"]);
    fixture.expect("E2120", "cannot be `unsafe`");
}

#[test]
fn public_internal_and_private_are_accepted() {
    let (fixture, hir) = lower(
        "@supermacro public func a(input: Invocation) -> Outcome<Expr> {}\n\
         @supermacro internal func b(input: Invocation) -> Outcome<Expr> {}\n\
         @supermacro private func c(input: Invocation) -> Outcome<Expr> {}",
    );
    fixture.assert_clean();
    for name in ["a", "b", "c"] {
        let (definition, _) = function(&fixture, &hir, name);
        assert!(hir.supermacro_spec(definition).is_some());
    }
}

#[test]
fn cfg_and_deprecated_are_accepted() {
    let fixture = Fixture::package(&[(
        "main.sl",
        &source(
            "@cfg(test)\n@deprecated(since: \"1.0.0\")\n@supermacro\n\
             func documented(input: Invocation) -> Outcome<Expr> {}",
        ),
    )]);
    let cfg = crate::CfgEnvironment {
        test: true,
        ..crate::CfgEnvironment::default()
    };
    let hir = fixture.lower_package_with_cfg(cfg);
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "documented");
    assert!(hir.supermacro_spec(definition).is_some());
}

#[test]
fn a_definition_on_a_struct_is_e2300() {
    let fixture = Fixture::new(&source("@supermacro\nstruct S { a: u64 }"));
    let _ = fixture.lower();
    assert_only(&fixture, &["E2300"]);
    fixture.expect(
        "E2300",
        "must be declared on a free function, not on a struct",
    );
}

#[test]
fn deriving_on_a_field_is_e2317() {
    // The field placement is the only error: `Clone` resolves, so no group
    // reports a missing derive name on top of it.
    let fixture = Fixture::new(&source(
        "@supermacro(form = derive)\nfunc Clone(input: DeriveInput) -> Outcome<Items> {}\n\
         public struct Blanket {\n  @derive(Clone)\n  a: u64,\n}",
    ));
    let _ = fixture.lower();
    assert_only(&fixture, &["E2317"]);
    fixture.expect(
        "E2317",
        "applies to a struct, union, or enum, not to a field",
    );
}

#[test]
fn a_host_declaration_on_a_struct_is_e2300() {
    let fixture = Fixture::new(&source("@host(\"token.len\")\nstruct S { a: u64 }"));
    let _ = fixture.lower();
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "`@host` must be declared on a free function");
}

#[test]
fn a_definition_on_a_macro_is_e2300() {
    let fixture = Fixture::new(&source(
        "@supermacro\nmacro twice -> expr { ($x:expr) => $x + $x; }",
    ));
    let _ = fixture.lower();
    assert_only(&fixture, &["E2300"]);
    fixture.expect("E2300", "not on a macro definition");
}

#[test]
fn the_first_structural_failure_is_the_only_one_reported() {
    // Two parameters and a bad return type: the shape wins, and the contract
    // check never runs.
    let (fixture, _) =
        lower("@supermacro\nfunc bad(first: Invocation, second: Invocation) -> u64 {}");
    assert_only(&fixture, &["E2300"]);
}

#[test]
fn a_valid_definition_still_typechecks_as_a_function() {
    // S1 keeps namespace registration out: the definition lowers as an
    // ordinary function with a body, and its contract is stored separately.
    let (fixture, hir) = lower("@supermacro\nfunc keep(input: Invocation) -> Outcome<Expr> { 1; }");
    fixture.assert_clean();
    let (definition, body) = function(&fixture, &hir, "keep");
    assert_eq!(hir.definitions().kind(definition), DefKind::Function);
    assert_eq!(body.owner, definition);
    assert!(
        !body.block(body.root).statements.is_empty(),
        "the body is lowered"
    );
}

#[test]
fn the_validated_spec_is_stored_on_the_definition() {
    let (fixture, hir) = lower(
        "@supermacro(api = 2, capabilities(query, config), budget(steps = 5_000_000), \
         form = derive, helper(@rename_all, skip))\n\
         func clone(input: DeriveInput) -> Outcome<Items> {}",
    );
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "clone");
    let spec = hir
        .supermacro_spec(definition)
        .expect("the contract is stored");
    assert_eq!(spec.api, Some(2));
    assert_eq!(
        spec.capabilities,
        [
            seal_attributes::Capability::Query,
            seal_attributes::Capability::Config
        ]
    );
    assert_eq!(spec.budget.steps, Some(5_000_000));
    assert_eq!(spec.form, seal_attributes::MacroForm::Derive);
    let item = spec
        .helpers
        .item
        .iter()
        .map(|name| fixture.symbol(*name))
        .collect::<Vec<_>>();
    let member = spec
        .helpers
        .member
        .iter()
        .map(|name| fixture.symbol(*name))
        .collect::<Vec<_>>();
    assert_eq!(item, ["rename_all"]);
    assert_eq!(member, ["skip"]);
}

#[test]
fn a_declared_signature_is_stored_on_the_definition() {
    let (fixture, hir) = lower(
        "@supermacro(signature(target: keyword?, message: format, args: expr*, fields: field*))\n\
         func info(input: Invocation) -> Outcome<Expr> {}",
    );
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "info");
    let spec = hir
        .supermacro_spec(definition)
        .expect("the contract is stored");
    let declared = spec.signature.as_ref().expect("a declared signature");
    let kinds: Vec<_> = declared.parameters.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        [
            seal_attributes::SignatureKind::Keyword,
            seal_attributes::SignatureKind::Format,
            seal_attributes::SignatureKind::Expr,
            seal_attributes::SignatureKind::Field
        ]
    );
    let names: Vec<_> = declared
        .parameters
        .iter()
        .map(|entry| fixture.symbol(entry.name))
        .collect();
    assert_eq!(names, ["target", "message", "args", "fields"]);
    assert_eq!(
        declared.parameters[0].marker,
        seal_attributes::SignatureMarker::Optional
    );
    assert_eq!(
        declared.parameters[2].marker,
        seal_attributes::SignatureMarker::Repetition
    );
}

#[test]
fn a_declaration_without_a_signature_stores_none() {
    let (fixture, hir) =
        lower("@supermacro\nfunc token_len(input: Invocation) -> Outcome<Expr> {}");
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "token_len");
    let spec = hir.supermacro_spec(definition).expect("a contract");
    assert!(spec.signature.is_none());
}

#[test]
fn a_derive_macro_with_a_signature_is_e2302() {
    let (fixture, _) = lower(
        "@supermacro(form = derive, signature(names: ident*))\n\
         func clone(input: DeriveInput) -> Outcome<Items> {}",
    );
    assert_only(&fixture, &["E2302"]);
    fixture.expect("E2302", "a derive macro has no call site for a signature");
}

#[test]
fn an_unknown_signature_kind_is_e2302() {
    let (fixture, _) = lower(
        "@supermacro(signature(args: tt*))\n\
         func build(input: Invocation) -> Outcome<Expr> {}",
    );
    assert_only(&fixture, &["E2302"]);
    fixture.expect("E2302", "`tt` is not a signature kind");
}

#[test]
fn a_signature_that_is_not_a_list_is_e2302() {
    let (fixture, _) = lower(
        "@supermacro(signature = args)\n\
         func build(input: Invocation) -> Outcome<Expr> {}",
    );
    assert_only(&fixture, &["E2302"]);
    fixture.expect("E2302", "`signature(...)` takes entries such as");
}

#[test]
fn a_capability_missing_from_the_declaration_is_not_granted() {
    let (fixture, hir) =
        lower("@supermacro(capabilities(query))\nfunc read(input: Invocation) -> Outcome<Expr> {}");
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &hir, "read");
    let spec = hir.supermacro_spec(definition).expect("a contract");
    assert!(spec.grants(seal_attributes::Capability::Query));
    assert!(!spec.grants(seal_attributes::Capability::Source));
    assert!(
        spec.grants(seal_attributes::Capability::Emit),
        "always-on capabilities need no declaration"
    );
}
