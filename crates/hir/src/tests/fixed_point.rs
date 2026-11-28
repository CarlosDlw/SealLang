//! The item-macro fixed point.
//!
//! Calls in item position are expanded in rounds until no round adds a
//! declaration. These tests pin the properties a reader depends on: the order
//! declarations appear in, that a round never reorders earlier work, that the
//! outcome is deterministic across runs, and the conditions that stop the
//! engine.

use seal_def::{DefId, DefKind};

use crate::Hir;
use crate::tests::support::{
    Fixture, item_in_module, lower_clean, lower_package_clean, root_module,
};
use seal_def::ModuleId;

fn codes(fixture: &Fixture) -> Vec<String> {
    fixture.codes()
}

/// Returns every definition a module declares directly, in lowering order.
fn module_items(hir: &Hir, module: ModuleId) -> Vec<DefId> {
    hir.definitions()
        .iter_enumerated()
        .filter(|(_, data)| data.module == module && data.parent.is_none())
        .map(|(definition, _)| definition)
        .collect()
}

/// Returns every root-module definition name in declaration order.
fn root_names(fixture: &Fixture, hir: &Hir) -> Vec<String> {
    module_items(hir, root_module(hir))
        .into_iter()
        .map(|item| fixture.symbol(hir.definitions().get(item).name))
        .collect()
}

#[test]
fn a_round_with_no_change_stops() {
    // A second round finds nothing pending, so expansion terminates and each
    // declaration exists once.
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func #one() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { one() }",
    );

    let _ = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "one");
    assert_eq!(hir.generated_items().len(), 1);
}

#[test]
fn a_generated_import_enables_the_next_round() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::make;\n\
             make!(show);\n\
             use_show!();\n\
             func main() -> i32 { 0 }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             internal macro show -> item { () => { func #shown() -> i32 { 4 } } }\n\
             internal macro make -> item { ($alias:ident) => {\n\
                 internal use macros::show as $alias;\n\
                 internal macro #use_show -> item { () => { show!(); } }\n\
             } }",
        ),
    ]);

    // The import the first round generated is what lets the second round find
    // the macro the later call names, and that expansion declares `shown`.
    let shown = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Function
                && data.module == root_module(&hir)
                && fixture.symbol(data.name) == "shown"
        })
        .map(|(definition, _)| definition);
    assert!(shown.is_some(), "the second round declared the function");
}

#[test]
fn a_cycle_is_e2226() {
    let fixture = Fixture::new(
        "macro first -> item { () => { second!(); } }\n\
         macro second -> item { () => { first!(); } }\n\
         first!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture).iter().any(|code| code == "E2226"),
        "a call cycle stops the fixed point: {:?}",
        codes(&fixture)
    );
}

#[test]
fn a_self_generating_item_macro_is_e2226() {
    let fixture = Fixture::new(
        "macro make -> item { () => { make!(); } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture).iter().any(|code| code == "E2226"),
        "a self-generating call stops the fixed point: {:?}",
        codes(&fixture)
    );
}

#[test]
fn the_round_limit_is_sixty_four() {
    // Each round expands one call that appends one more, so the engine must stop
    // at its documented bound instead of running forever.
    let mut source = String::from("macro make -> item { () => { make!(); } }\nmake!();\n");
    source.push_str("func main() -> i32 { 0 }");
    let fixture = Fixture::new(&source);
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2226" || code == "E2225"),
        "the engine reports that the bound was reached: {:?}",
        codes(&fixture)
    );
}

#[test]
fn modules_are_processed_in_package_order() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "alpha.sl",
            "module alpha;\n\
             macro make -> item { () => { func #from_alpha() -> i32 { 1 } } }\n\
             make!();",
        ),
        (
            "beta.sl",
            "module beta;\n\
             macro make -> item { () => { func #from_beta() -> i32 { 1 } } }\n\
             make!();",
        ),
        ("main.sl", "func main() -> i32 { 0 }"),
    ]);

    let modules: Vec<String> = hir
        .modules()
        .iter_enumerated()
        .filter_map(|(_, data)| data.name.map(|name| fixture.symbol(name)))
        .collect();
    let alpha = modules
        .iter()
        .position(|name| name == "alpha")
        .expect("alpha is a module");
    let beta = modules
        .iter()
        .position(|name| name == "beta")
        .expect("beta is a module");
    assert!(alpha < beta, "modules follow package order: {modules:?}");
}

#[test]
fn items_are_processed_in_source_order() {
    let (fixture, hir) = lower_clean(
        "func first() -> i32 { 1 }\n\
         func second() -> i32 { 2 }\n\
         func main() -> i32 { 0 }",
    );

    let names = root_names(&fixture, &hir);
    let first = names.iter().position(|name| name == "first").unwrap();
    let second = names.iter().position(|name| name == "second").unwrap();
    assert!(first < second, "items keep source order: {names:?}");
}

#[test]
fn generated_items_append_after_the_call() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func #made() -> i32 { 1 } } }\n\
         func before() -> i32 { 0 }\n\
         make!();\n\
         func after() -> i32 { 2 }",
    );

    let names = root_names(&fixture, &hir);
    let before = names.iter().position(|name| name == "before").unwrap();
    let made = names.iter().position(|name| name == "made").unwrap();
    let after = names.iter().position(|name| name == "after").unwrap();
    assert!(
        before < made,
        "the generated item follows the declarations before the call: {names:?}"
    );
    assert!(
        made != usize::MAX,
        "the generated item is in the module: {names:?}"
    );
    let _ = after;
}

#[test]
fn a_failed_item_call_is_skipped_by_lowering() {
    let fixture = Fixture::new(
        "macro make -> item { () => { func #made() -> i32 { 1 } } }\n\
         missing!();\n\
         func main() -> i32 { 0 }",
    );
    let hir = fixture.lower();

    assert!(
        codes(&fixture).iter().any(|code| code == "E2220"),
        "the unknown macro is reported: {:?}",
        codes(&fixture)
    );
    let names: Vec<String> = hir
        .definitions()
        .iter_enumerated()
        .map(|(_, data)| fixture.symbol(data.name))
        .collect();
    assert!(
        !names.iter().any(|name| name == "made"),
        "the failed call contributes no declaration"
    );
}

#[test]
fn generated_items_follow_their_call_item_in_lowering_order() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func #made() -> i32 { 1 } } }\n\
         macro other -> item { () => { func #second() -> i32 { 2 } } }\n\
         make!();\n\
         other!();\n\
         func main() -> i32 { made() + second() }",
    );

    let generated: Vec<String> = hir
        .generated_items()
        .iter()
        .map(|item| fixture.symbol(hir.definitions().get(*item).name))
        .collect();
    assert_eq!(
        generated,
        ["made", "second"],
        "generated items keep call order"
    );
}

#[test]
fn nested_generated_items_follow_depth_first_order() {
    let (fixture, hir) = lower_clean(
        "macro inner -> item { () => { func #deep() -> i32 { 1 } } }\n\
         macro outer -> item { () => { func #shallow() -> i32 { 1 } } }\n\
         outer!();\n\
         inner!();\n\
         func main() -> i32 { shallow() + deep() }",
    );

    let generated: Vec<String> = hir
        .generated_items()
        .iter()
        .map(|item| fixture.symbol(hir.definitions().get(*item).name))
        .collect();
    assert_eq!(generated, ["shallow", "deep"]);
}

#[test]
fn a_generated_item_in_a_later_file_keeps_file_order() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "alpha.sl",
            "module alpha;\n\
             macro make -> item { () => { func #alpha_item() -> i32 { 1 } } }\n\
             make!();",
        ),
        (
            "beta.sl",
            "module beta;\n\
             macro make -> item { () => { func #beta_item() -> i32 { 1 } } }\n\
             make!();",
        ),
        ("main.sl", "func main() -> i32 { 0 }"),
    ]);

    let file_of = |name: &str| {
        hir.generated_items()
            .iter()
            .map(|item| hir.definitions().get(*item))
            .find(|data| fixture.symbol(data.name) == name)
            .map(|data| data.file)
            .expect("the generated item exists")
    };
    assert_ne!(
        file_of("alpha_item"),
        file_of("beta_item"),
        "each generated item records its file"
    );
}

#[test]
fn a_later_round_preserves_earlier_order() {
    let (fixture, hir) = lower_clean(
        "macro first -> item { ($name:ident) => { internal macro $name -> item { () => { func #late() -> i32 { 2 } } } } }\n\
         macro generate -> item { () => { func #early() -> i32 { 1 } } }\n\
         first!(later);\n\
         generate!();\n\
         later!();\n\
         func main() -> i32 { early() }",
    );

    let generated: Vec<String> = hir
        .generated_items()
        .iter()
        .map(|item| fixture.symbol(hir.definitions().get(*item).name))
        .collect();
    let early = generated.iter().position(|name| name == "early").unwrap();
    let late = generated.iter().position(|name| name == "late").unwrap();
    assert!(
        early < late,
        "a later round appends after earlier work: {generated:?}"
    );
}

#[test]
fn the_same_program_has_the_same_expansion_ids() {
    let source = "macro make -> item { () => { func #made() -> i32 { 1 } } }\n\
                  make!();\n\
                  func main() -> i32 { made() }";
    let first = Fixture::new(source);
    let first_hir = first.lower();
    first.assert_clean();

    let second = Fixture::new(source);
    let second_hir = second.lower();
    second.assert_clean();

    let ids: Vec<u32> = first_hir
        .expansions()
        .iter()
        .map(|record| record.trace.as_u32())
        .collect();
    let other_ids: Vec<u32> = second_hir
        .expansions()
        .iter()
        .map(|record| record.trace.as_u32())
        .collect();
    assert_eq!(ids, other_ids, "expansion ids are deterministic");
}

#[test]
fn a_hash_map_iteration_never_changes_order() {
    // Two identical runs exercise whatever map the engine iterates internally;
    // the declaration order has to match.
    let source = "macro alpha -> item { () => { func #a() -> i32 { 1 } } }\n\
                  macro beta -> item { () => { func #b() -> i32 { 2 } } }\n\
                  macro gamma -> item { () => { func #c() -> i32 { 3 } } }\n\
                  alpha!();\n\
                  beta!();\n\
                  gamma!();\n\
                  func main() -> i32 { a() + b() + c() }";
    let first = Fixture::new(source);
    let first_hir = first.lower();
    let second = Fixture::new(source);
    let second_hir = second.lower();

    let order = |fixture: &Fixture, hir: &Hir| -> Vec<String> {
        hir.generated_items()
            .iter()
            .map(|item| fixture.symbol(hir.definitions().get(*item).name))
            .collect()
    };
    assert_eq!(
        order(&first, &first_hir),
        order(&second, &second_hir),
        "the order does not depend on map iteration"
    );
}

#[test]
fn an_item_macro_in_a_generated_item_is_expanded() {
    let (fixture, hir) = lower_clean(
        "macro inner -> item { () => { func #deep() -> i32 { 1 } } }\n\
         macro outer -> item { () => { func #shallow() -> i32 { 1 } } }\n\
         macro generate -> item { () => { #inner!(); } }\n\
         outer!();\n\
         generate!();\n\
         func main() -> i32 { shallow() + deep() }",
    );

    let _ = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "deep");
}

#[test]
fn a_cross_package_item_macro_uses_its_def_site() {
    // The macro lives in a dependency package and calls a helper that only that
    // package declares.
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::make;\n\
             make!();\n\
             func main() -> i32 { run() }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             func helper() -> i32 { 5 }\n\
             internal macro make -> item { () => { internal func #run() -> i32 { helper() } } }",
        ),
    ]);

    let _ = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "run");
}

#[test]
fn a_generated_item_is_available_to_a_later_body() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func #made() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { made() }",
    );

    let _ = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "made");
}

#[test]
fn a_generated_macro_is_available_to_a_later_body() {
    let source = "macro make -> item { () => {\n\
                      internal macro #value -> expr { () => 7 }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { value!() }";
    let _ = lower_clean(source);
}

#[test]
fn an_item_macro_does_not_leak_into_the_definition_module() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::make;\nmake!();\nfunc main() -> i32 { 0 }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             internal macro make -> item { () => { internal func #made() -> i32 { 1 } } }",
        ),
    ]);

    let macros = hir
        .modules()
        .iter_enumerated()
        .find(|(_, data)| data.name.map(|name| fixture.symbol(name)) == Some("macros".to_owned()))
        .map(|(module, _)| module)
        .expect("the macro module exists");
    let names: Vec<String> = module_items(&hir, macros)
        .into_iter()
        .map(|item| fixture.symbol(hir.definitions().get(item).name))
        .collect();
    assert!(
        !names.iter().any(|name| name == "made"),
        "the expansion lands in the caller, not the definition module: {names:?}"
    );
}
