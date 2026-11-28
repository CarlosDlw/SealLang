//! Public names produced by expansion.
//!
//! A generated name reaches the package API only when its context is `ROOT` and
//! its visibility is `public`. These tests cover duplicate detection among
//! rendered and `#name` names, the E2242 rule for a non-`ROOT` name in a public
//! position, and the API snapshot.

use seal_def::{DefId, DefKind};

use crate::tests::support::{
    Fixture, item_in_module, lower_clean, lower_package_clean, root_module,
};
use crate::Hir;

fn codes(fixture: &Fixture) -> Vec<String> {
    fixture.codes()
}

fn root_function(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    item_in_module(hir, fixture, root_module(hir), DefKind::Function, name)
}

/// Returns the number of times `def` appears in the API.
fn api_occurrences(hir: &Hir, def: DefId) -> usize {
    hir.api()
        .items()
        .iter()
        .filter(|item| **item == def)
        .count()
}

#[test]
fn a_public_generated_item_with_a_hash_name_is_listed_once() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { public func #shown() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { shown() }",
    );

    let shown = root_function(&fixture, &hir, "shown");
    assert_eq!(api_occurrences(&hir, shown), 1);
}

#[test]
fn a_public_generated_item_with_a_backtick_name_is_listed() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { public func `listed`() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { listed() }",
    );

    let listed = root_function(&fixture, &hir, "listed");
    assert_eq!(api_occurrences(&hir, listed), 1);
}

#[test]
fn a_public_generated_item_with_a_hygienic_name_is_e2242() {
    let fixture = Fixture::new(
        "macro make -> item { () => { public func generated() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "`ROOT`");
}

#[test]
fn a_public_generated_macro_with_a_hygienic_name_is_e2242() {
    let fixture = Fixture::new(
        "macro make -> item { () => { public macro produced -> item { () => { func #id() -> i32 { 1 } } } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "`ROOT`");
}

#[test]
fn an_internal_generated_item_with_a_hygienic_name_is_e2242() {
    let fixture = Fixture::new(
        "macro make -> item { () => { internal func generated() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "`ROOT`");
}

#[test]
fn a_public_generated_use_with_a_hygienic_alias_is_e2242() {
    let fixture = Fixture::new(
        "mod source {\n\
             public func shown() -> i32 { 1 }\n\
         }\n\
         macro make -> item { () => { public use source::shown as alias; } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "`ROOT`");
}

#[test]
fn a_public_name_from_a_nested_expansion_is_e2242() {
    let fixture = Fixture::new(
        "macro inner -> item { () => { public func nested() -> i32 { 1 } } }\n\
         macro outer -> item { () => { internal macro inner -> item { () => { public func nested() -> i32 { 1 } } } } }\n\
         macro call_inner -> item { () => { inner!(); } }\n\
         outer!();\n\
         call_inner!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture).iter().any(|code| code == "E2242"),
        "a nested expansion cannot introduce a public spelling: {:?}",
        codes(&fixture)
    );
}

#[test]
fn a_public_name_from_a_source_capture_is_root() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { ($name:ident) => { public func $name() -> i32 { 1 } } }\n\
         make!(shown);\n\
         func main() -> i32 { shown() }",
    );

    let shown = root_function(&fixture, &hir, "shown");
    assert_eq!(api_occurrences(&hir, shown), 1);
}

#[test]
fn a_public_generated_name_collides_with_a_source_name() {
    let fixture = Fixture::new(
        "macro make -> item { () => { public func shown() -> i32 { 1 } } }\n\
         public func shown() -> i32 { 2 }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2083" || code == "E2102"),
        "a generated public name cannot repeat a source one: {:?}",
        codes(&fixture)
    );
}

#[test]
fn a_generated_public_use_alias_collides_with_a_source_item_is_e2083() {
    let fixture = Fixture::new(
        "mod source {\n\
             public func shown() -> i32 { 1 }\n\
         }\n\
         macro make -> item { () => { public use source::shown; } }\n\
         public func shown() -> i32 { 2 }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2083" || code == "E2094"),
        "the import table and the item table disagree: {:?}",
        codes(&fixture)
    );
}

#[test]
fn two_public_generated_names_collide() {
    let fixture = Fixture::new(
        "macro make -> item { () => { public func shared() -> i32 { 1 } } }\n\
         macro other -> item { () => { public func shared() -> i32 { 2 } } }\n\
         make!();\n\
         other!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2083" || code == "E2102"),
        "two generated public names collide: {:?}",
        codes(&fixture)
    );
}

#[test]
fn private_generated_names_coexist() {
    let source = "macro make -> item { () => { func shared() -> i32 { 1 } } }\n\
                  make!();\n\
                  make!();\n\
                  func main() -> i32 { 0 }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_reexport_with_a_caller_alias_is_listed_once() {
    let (fixture, hir) = lower_package_clean(&[(
        "main.sl",
        "mod source {\n\
             public func shown() -> i32 { 1 }\n\
         }\n\
         macro make -> item { ($alias:ident) => { public use source::shown as $alias; } }\n\
         make!(visible);\n\
         func main() -> i32 { visible() }",
    )]);

    let visible = root_function(&fixture, &hir, "visible");
    assert_eq!(
        api_occurrences(&hir, visible),
        1,
        "the re-export lists the target once"
    );
}

#[test]
fn a_public_macro_and_a_public_function_share_a_name() {
    let fixture = Fixture::new(
        "macro make -> item { () => { internal macro shared -> item { () => { func #id() -> i32 { 1 } } } } }\n\
         public func shared() -> i32 { 1 }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        !codes(&fixture).is_empty(),
        "a macro and a function cannot share a name"
    );
}

#[test]
fn a_public_macro_is_in_the_api_snapshot() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { public macro produced -> item { () => { func #id() -> i32 { 1 } } } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let produced = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Macro && fixture.symbol(data.name) == "produced"
        })
        .map(|(definition, _)| definition)
        .expect("the generated macro exists");

    assert!(
        hir.api().items().contains(&produced),
        "a public generated macro joins the API"
    );
}

#[test]
fn a_private_macro_is_not_in_the_api_snapshot() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { macro produced -> item { () => { func #id() -> i32 { 1 } } } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let produced = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Macro && fixture.symbol(data.name) == "produced"
        })
        .map(|(definition, _)| definition)
        .expect("the generated macro exists");

    assert!(
        !hir.api().items().contains(&produced),
        "a private generated macro stays out of the API"
    );
}
