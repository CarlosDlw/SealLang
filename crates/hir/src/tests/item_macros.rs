//! Item-position macro calls.
//!
//! A call in item position appends its declarations to the invoking module
//! before any body is lowered. These tests cover the kinds an item macro may
//! produce, where the declarations land, the fixed point that resolves a call
//! whose macro a later call generated, and the diagnostics of a call that
//! cannot settle.

use seal_ast::MacroKind;
use seal_def::DefKind;

use crate::CfgEnvironment;
use crate::tests::support::{
    Fixture, child_module, function, item_in_module, lower_clean, lower_package_clean, root_module,
};

fn cfg_with(features: &[&str]) -> CfgEnvironment {
    CfgEnvironment {
        features: features
            .iter()
            .map(|feature| (*feature).to_owned())
            .collect(),
        ..CfgEnvironment::default()
    }
}

#[test]
fn generates_a_function() {
    let source = "macro make -> item { () => { func helper() -> i32 { 7 } } }\n\
                  make!();\n\
                  func main() -> i32 { helper() }";
    let (fixture, hir) = lower_clean(source);

    let helper = item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Function,
        "helper",
    );
    assert!(
        hir.body_of(helper).is_some(),
        "the generated body is lowered"
    );
    let (_, main) = function(&fixture, &hir, "main");
    assert!(hir.block(main.root).tail.is_some());
}

#[test]
fn generates_a_struct() {
    let source = "macro make -> item { () => { struct Point { x: i32 } } }\n\
                  make!();\n\
                  func origin() -> Point { Point { x: 0 } }";
    let (fixture, hir) = lower_clean(source);

    let point = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Struct, "Point");
    let adt = hir.adt(point).expect("the struct has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).fields.len(), 1);
}

#[test]
fn generates_an_enum() {
    let source = "macro make -> item { () => { enum Color { Red, Green } } }\n\
                  make!();\n\
                  func first() -> Color { Color::Red }";
    let (fixture, hir) = lower_clean(source);

    let color = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Enum, "Color");
    let adt = hir.adt(color).expect("the enum has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).variants.len(), 2);
}

#[test]
fn generates_a_const() {
    let source = "macro make -> item { () => { const ANSWER: i32 = 42; } }\n\
                  make!();\n\
                  func main() -> i32 { ANSWER }";
    let (fixture, hir) = lower_clean(source);

    let answer = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Const, "ANSWER");
    assert!(hir.body_of(answer).is_some(), "the initializer is lowered");
}

#[test]
fn generates_a_static() {
    let source = "macro make -> item { () => { static COUNTER: i32 = 0; } }\n\
                  make!();\n\
                  func main() -> i32 { COUNTER }";
    let (fixture, hir) = lower_clean(source);

    item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Static,
        "COUNTER",
    );
}

#[test]
fn generates_a_type_alias() {
    let source = "macro make -> item { () => { type Id = i32; } }\n\
                  make!();\n\
                  func zero() -> Id { 0 }";
    let (fixture, hir) = lower_clean(source);

    item_in_module(&hir, &fixture, root_module(&hir), DefKind::TypeAlias, "Id");
}

#[test]
fn generates_an_impl_block() {
    let source = "struct Point { x: i32 }\n\
                  macro make -> item { () => { impl Point { func origin() -> i32 { 5 } } } }\n\
                  make!();\n\
                  func read() -> i32 { Point::origin() }";
    let (fixture, hir) = lower_clean(source);

    let root = root_module(&hir);
    let point = item_in_module(&hir, &fixture, root, DefKind::Struct, "Point");
    let origin = hir.method(point, fixture.interner.intern("origin"));
    assert!(origin.is_some(), "the generated method joins the impl");
}

#[test]
fn generates_a_trait_impl() {
    let source = "trait Show { func show() -> i32; }\n\
                  struct Point { x: i32 }\n\
                  macro make -> item { () => { impl Show for Point { func show() -> i32 { 1 } } } }\n\
                  make!();\n\
                  func read() -> i32 { Point::show() }";
    let (fixture, hir) = lower_clean(source);

    let root = root_module(&hir);
    let show = item_in_module(&hir, &fixture, root, DefKind::Trait, "Show");
    assert!(
        hir.trait_impls()
            .iter()
            .any(|implementation| implementation.trait_ref.trait_def == show),
        "the generated trait implementation is registered"
    );
}

#[test]
fn generates_zero_items() {
    let source = "macro nothing -> item { () => {} }\n\
                  nothing!();\n\
                  func main() -> i32 { 0 }";
    let (fixture, hir) = lower_clean(source);

    assert_eq!(hir.expansions().len(), 1, "the call still runs");
    let _ = fixture;
    let _ = root_module(&hir);
}

#[test]
fn generates_many_items() {
    let source = "macro many -> item { () => {\n\
                      func one() -> i32 { 1 }\n\
                      func two() -> i32 { 2 }\n\
                      struct Pair { a: i32, b: i32 }\n\
                  } }\n\
                  many!();\n\
                  func main() -> i32 { one() + two() }";
    let (fixture, hir) = lower_clean(source);

    let root = root_module(&hir);
    for name in ["one", "two"] {
        item_in_module(&hir, &fixture, root, DefKind::Function, name);
    }
    item_in_module(&hir, &fixture, root, DefKind::Struct, "Pair");
}

#[test]
fn generated_items_belong_to_the_invocation_module() {
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "module app;\nroot::make!();"),
        (
            "macro.sl",
            "macro make -> item { () => { func helper() -> i32 { 1 } } }",
        ),
    ]);

    let app = child_module(&hir, &fixture, root_module(&hir), "app");
    let helper = item_in_module(&hir, &fixture, app, DefKind::Function, "helper");
    assert_eq!(hir.definitions().get(helper).module, app);
}

#[test]
fn a_generated_item_is_visible_after_its_call_site() {
    let source = "macro make -> item { () => { func helper() -> i32 { 1 } } }\n\
                  make!();\n\
                  func main() -> i32 { helper() }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let tail = hir.block(main.root).tail.expect("main has a tail");
    assert!(matches!(hir.expr(tail).kind, crate::ExprKind::Call { .. }));
}

#[test]
fn forward_reference_to_a_generated_item() {
    let source = "macro make -> item { () => { func helper() -> i32 { 1 } } }\n\
                  func main() -> i32 { helper() }\n\
                  make!();";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(hir.block(main.root).tail.is_some());
}

#[test]
fn two_calls_append_two_units() {
    let source = "macro first -> item { () => { func one() -> i32 { 1 } } }\n\
                  macro second -> item { () => { func two() -> i32 { 2 } } }\n\
                  first!();\n\
                  second!();\n\
                  func main() -> i32 { one() + two() }";
    let (fixture, hir) = lower_clean(source);

    let root = root_module(&hir);
    item_in_module(&hir, &fixture, root, DefKind::Function, "one");
    item_in_module(&hir, &fixture, root, DefKind::Function, "two");
    let expansions = hir
        .expansions()
        .iter()
        .filter(|record| record.kind == MacroKind::Item)
        .count();
    assert_eq!(expansions, 2, "each call records one expansion");
}

#[test]
fn an_item_macro_in_a_second_module_is_expanded() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "module app;\nother::make!();\nfunc helper() -> i32 { 1 }",
        ),
        (
            "other.sl",
            "module other;\nmacro make -> item { () => { func generated() -> i32 { 2 } } }",
        ),
    ]);

    let app = child_module(&hir, &fixture, root_module(&hir), "app");
    let other = child_module(&hir, &fixture, root_module(&hir), "other");
    item_in_module(&hir, &fixture, app, DefKind::Function, "helper");
    item_in_module(&hir, &fixture, app, DefKind::Function, "generated");
    assert!(
        hir.items_in_module(other)
            .into_iter()
            .all(|def| fixture.symbol(hir.definitions().name(def)) != "generated"),
        "the caller's module owns the generated item"
    );
}

#[test]
fn a_generated_macro_is_callable_in_the_next_round() {
    let source = "macro outer -> item { () => {\n\
                      macro inner -> item { () => { func deep() -> i32 { 3 } } }\n\
                  } }\n\
                  outer!();\n\
                  inner!();\n\
                  func main() -> i32 { deep() }";
    let (fixture, hir) = lower_clean(source);

    item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "deep");
}

#[test]
fn a_generated_module_is_e2243() {
    let fixture = Fixture::new(
        "macro bad -> item { () => { module child; } }\n\
         bad!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2243", "a macro cannot generate a module");
}

#[test]
fn a_generated_module_does_not_change_the_graph() {
    let fixture = Fixture::new(
        "macro bad -> item { () => { module child; } }\n\
         bad!();\n\
         func main() -> i32 { 0 }",
    );
    let hir = fixture.lower();

    assert!(
        hir.child_module(
            hir.package(hir.primary_package()).root,
            fixture.interner.intern("child")
        )
        .is_none(),
        "the rejected module never joins the tree"
    );
}

#[test]
fn a_generated_cfg_false_item_is_absent() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "macro make -> item { () => { @cfg(feature(\"extra\")) func hidden() -> i32 { 0 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package();
    fixture.assert_clean();

    let root = hir.package(hir.primary_package()).root;
    let hidden = fixture.interner.intern("hidden");
    assert!(
        hir.items_in_module(root)
            .into_iter()
            .all(|def| hir.definitions().name(def) != hidden)
    );
}

#[test]
fn a_generated_cfg_true_item_is_present() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "macro make -> item { () => { @cfg(feature(\"extra\")) func shown() -> i32 { 0 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(cfg_with(&["extra"]));
    fixture.assert_clean();

    item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Function,
        "shown",
    );
}

#[test]
fn an_expr_macro_at_item_position_is_e2221() {
    let fixture = Fixture::new(
        "macro value -> expr { () => 1 }\n\
         value!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used in item position");
}

#[test]
fn an_unknown_item_macro_is_e2220() {
    let fixture = Fixture::new(
        "missing!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2220", "unknown macro `missing`");
}

#[test]
fn an_item_call_cycle_is_e2226() {
    let fixture = Fixture::new(
        "macro a -> item { () => { b!(); } }\n\
         macro b -> item { () => { a!(); } }\n\
         a!();",
    );
    let _ = fixture.lower();

    fixture.expect("E2226", "does not terminate");
}

#[test]
fn an_item_call_does_not_create_a_definition() {
    let source = "macro make -> item { () => { func helper() -> i32 { 1 } } }\n\
                  make!();\n\
                  func main() -> i32 { helper() }";
    let (fixture, hir) = lower_clean(source);

    let call = fixture.interner.intern("make");
    assert_eq!(
        hir.definitions()
            .iter()
            .filter(|data| data.name == call)
            .count(),
        1,
        "only the macro declaration carries the name"
    );
}
