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
    Fixture, child_module, function, item_in_module, lower_clean, lower_package_clean, path_res,
    root_module, tail,
};

/// Resolves the callee of a call, which is where a call expression's path lives.
fn callee_res(body: &crate::Body, call: crate::HirExprId) -> crate::Res {
    let crate::ExprKind::Call { callee, .. } = body.expr(call).kind else {
        panic!("expected a call expression");
    };
    path_res(body, callee)
}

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
    let source = "macro make -> item { () => { func #helper() -> i32 { 7 } } }\n\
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
    assert!(main.block(main.root).tail.is_some());
}

#[test]
fn generates_a_struct() {
    let source = "macro make -> item { () => { struct #Point { x: i32 } } }\n\
                  make!();\n\
                  func origin() -> Point { Point { x: 0 } }";
    let (fixture, hir) = lower_clean(source);

    let point = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Struct, "Point");
    let adt = hir.adt(point).expect("the struct has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).fields.len(), 1);
}

#[test]
fn generates_an_enum() {
    let source = "macro make -> item { () => { enum #Color { Red, Green } } }\n\
                  make!();\n\
                  func first() -> Color { Color::Red }";
    let (fixture, hir) = lower_clean(source);

    let color = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Enum, "Color");
    let adt = hir.adt(color).expect("the enum has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).variants.len(), 2);
}

#[test]
fn generates_a_const() {
    let source = "macro make -> item { () => { const #ANSWER: i32 = 42; } }\n\
                  make!();\n\
                  func main() -> i32 { ANSWER }";
    let (fixture, hir) = lower_clean(source);

    let answer = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Const, "ANSWER");
    assert!(hir.body_of(answer).is_some(), "the initializer is lowered");
}

#[test]
fn generates_a_static() {
    let source = "macro make -> item { () => { static #COUNTER: i32 = 0; } }\n\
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
    let source = "macro make -> item { () => { type #Id = i32; } }\n\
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
                      func #one() -> i32 { 1 }\n\
                      func #two() -> i32 { 2 }\n\
                      struct #Pair { a: i32, b: i32 }\n\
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
            "macro make -> item { () => { func #helper() -> i32 { 1 } } }",
        ),
    ]);

    let app = child_module(&hir, &fixture, root_module(&hir), "app");
    let helper = item_in_module(&hir, &fixture, app, DefKind::Function, "helper");
    assert_eq!(hir.definitions().get(helper).module, app);
}

#[test]
fn a_generated_item_is_visible_after_its_call_site() {
    let source = "macro make -> item { () => { func #helper() -> i32 { 1 } } }\n\
                  make!();\n\
                  func main() -> i32 { helper() }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let tail = main.block(main.root).tail.expect("main has a tail");
    assert!(matches!(main.expr(tail).kind, crate::ExprKind::Call { .. }));
}

#[test]
fn forward_reference_to_a_generated_item() {
    let source = "macro make -> item { () => { func #helper() -> i32 { 1 } } }\n\
                  func main() -> i32 { helper() }\n\
                  make!();";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(main.block(main.root).tail.is_some());
}

#[test]
fn two_calls_append_two_units() {
    let source = "macro first -> item { () => { func #one() -> i32 { 1 } } }\n\
                  macro second -> item { () => { func #two() -> i32 { 2 } } }\n\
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
                      macro #inner -> item { () => { func deep() -> i32 { 3 } } }\n\
                  } }\n\
                  outer!();\n\
                  inner!();\n\
                  func main() -> i32 { 0 }";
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

    fixture.expect("E2221", "cannot be used as an item");
}

#[test]
fn a_ty_macro_at_item_position_is_e2221() {
    let fixture = Fixture::new(
        "macro ty_of -> ty { () => i32 }\n\
         ty_of!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used as an item");
}

#[test]
fn a_pat_macro_at_item_position_is_e2221() {
    let fixture = Fixture::new(
        "macro binding -> pat { () => value }\n\
         binding!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used as an item");
}

#[test]
fn a_stmt_macro_at_item_position_is_e2221() {
    let fixture = Fixture::new(
        "macro step -> stmt { () => let value = 1; }\n\
         step!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used as an item");
}

#[test]
fn an_item_call_inside_a_block_is_e2221() {
    let fixture = Fixture::new(
        "macro make -> item { () => { func #helper() {} } }\n\
         func main() -> i32 { make!(); 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used as an expression");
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
    let source = "macro make -> item { () => { func #helper() -> i32 { 1 } } }\n\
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

#[test]
fn a_generated_name_is_visible_inside_its_own_expansion() {
    let source = "macro make -> item { () => {\n\
                      func deep() -> i32 { 3 }\n\
                      func #run() -> i32 { deep() }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { run() }";
    let (fixture, hir) = lower_clean(source);

    let run = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "run");
    let body = hir.body_of(run).expect("run has a body");
    let expected = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "deep");
    match callee_res(body, tail(body)) {
        crate::Res::Function(def) => assert_eq!(
            def, expected,
            "the body resolves the name its own expansion wrote"
        ),
        other => panic!("expected a resolved function, got {other:?}"),
    }
}

#[test]
fn a_generated_private_name_is_not_spelled_by_the_caller() {
    let fixture = Fixture::new(
        "macro make -> item { () => { func hidden() -> i32 { 0 } } }\n\
         make!();\n\
         func main() -> i32 { hidden() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2002", "cannot find `hidden` in this scope");
}

#[test]
fn two_expansions_declare_the_same_private_name() {
    let source = "macro one -> item { () => {\n\
                      func helper() -> i32 { 1 }\n\
                      func #first() -> i32 { helper() }\n\
                  } }\n\
                  macro two -> item { () => {\n\
                      func helper() -> i32 { 2 }\n\
                      func #second() -> i32 { helper() }\n\
                  } }\n\
                  one!();\n\
                  two!();\n\
                  func main() -> i32 { first() + second() }";
    let (fixture, hir) = lower_clean(source);

    for name in ["first", "second", "helper"] {
        let _ = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, name);
    }
    assert_eq!(
        hir.items_in_module(root_module(&hir))
            .into_iter()
            .filter(|def| {
                hir.definitions().kind(*def) == DefKind::Function
                    && fixture.symbol(hir.definitions().name(*def)) == "helper"
            })
            .count(),
        2,
        "each expansion keeps its own helper"
    );
}

#[test]
fn a_source_name_and_a_generated_private_name_coexist() {
    let source = "func helper() -> i32 { 5 }\n\
                  macro make -> item { () => {\n\
                      func helper() -> i32 { 6 }\n\
                      func #run() -> i32 { helper() }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { helper() + run() }";
    let (fixture, hir) = lower_clean(source);

    let run = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "run");
    let helper = fixture.interner.intern("helper");
    let helpers: Vec<_> = hir
        .items_in_module(root_module(&hir))
        .into_iter()
        .filter(|def| {
            hir.definitions().kind(*def) == DefKind::Function
                && hir.definitions().name(*def) == helper
        })
        .collect();
    assert_eq!(
        helpers.len(),
        2,
        "the source and the generated helper coexist"
    );
    let (source_helper, generated_helper) = (helpers[0], helpers[1]);

    let body = hir.body_of(run).expect("run has a body");
    match callee_res(body, tail(body)) {
        crate::Res::Function(def) => {
            assert_eq!(def, generated_helper, "run calls the helper it generated");
        }
        other => panic!("expected a resolved function, got {other:?}"),
    }

    let (_, main) = function(&fixture, &hir, "main");
    let sum = tail(main);
    let crate::ExprKind::Binary { lhs, .. } = main.expr(sum).kind else {
        panic!("main ends in a sum");
    };
    match callee_res(main, lhs) {
        crate::Res::Function(def) => {
            assert_eq!(def, source_helper, "main calls the source helper");
        }
        other => panic!("expected a resolved function, got {other:?}"),
    }
}

#[test]
fn a_generated_public_name_is_e2242() {
    let fixture = Fixture::new(
        "macro make -> item { () => { public func hidden() -> i32 { 0 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "is not visible to the code around the call");
}

#[test]
fn a_generated_internal_name_is_e2242() {
    let fixture = Fixture::new(
        "macro make -> item { () => { internal func hidden() -> i32 { 0 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "is not visible to the code around the call");
}

#[test]
fn a_generated_public_name_from_the_caller_is_visible() {
    let source = "macro make -> item { () => { public func #shown() -> i32 { 4 } } }\n\
                  make!();\n\
                  func main() -> i32 { shown() }";
    let (fixture, hir) = lower_clean(source);

    let _ = item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Function,
        "shown",
    );
}

#[test]
fn a_generated_struct_is_usable_inside_its_expansion() {
    let source = "macro make -> item { () => {\n\
                      struct Widget { x: i32 }\n\
                      func #build() -> Widget { Widget { x: 1 } }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { let widget = build(); widget.x }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_enum_is_matchable_inside_its_expansion() {
    let source = "macro make -> item { () => {\n\
                      enum Mode { On, Off }\n\
                      func #read(mode: Mode) -> i32 {\n\
                          match mode { Mode::On => 1, Mode::Off => 0 }\n\
                      }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { 0 }";
    let _ = lower_clean(source);
}

#[test]
fn an_identifier_template_names_a_generated_item() {
    let source = "macro make -> item { ($name:ident) => { func `get_$name`() -> i32 { 9 } } }\n\
                  make!(thing);\n\
                  func main() -> i32 { get_thing() }";
    let (fixture, hir) = lower_clean(source);

    let _ = item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Function,
        "get_thing",
    );
}

#[test]
fn generates_a_method() {
    let source = "struct Worker {}\n\
                  macro make -> item { () => { impl Worker { func work() -> i32 { 3 } } } }\n\
                  make!();\n\
                  func main() -> i32 { (Worker {}).work() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_public_item_with_a_caller_name_is_in_the_api() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { public func #shown() -> i32 { 4 } } }\n\
         make!();\n\
         func main() -> i32 { shown() }",
    );

    let shown = item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Function,
        "shown",
    );
    assert!(
        hir.api().items().contains(&shown),
        "a public generated item joins the API"
    );
}

#[test]
fn a_generated_private_item_is_not_in_the_api() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func hidden() -> i32 { 4 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let hidden = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == "hidden")
        .map(|(definition, _)| definition)
        .expect("the generated function exists");

    assert!(
        !hir.api().items().contains(&hidden),
        "a private generated item stays out of the API"
    );
    assert!(hir.is_generated_def(hidden), "the item is generated");
}

#[test]
fn a_generated_item_body_uses_a_def_site_helper() {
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
             internal macro make -> item { () => { public func #run() -> i32 { helper() } } }",
        ),
    ]);

    // The body resolves at the macro's definition site, where `helper` lives;
    // the invoking module has no such name.
    let run = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "run");
    let (definition, _) = function(&fixture, &hir, "run");
    assert_eq!(run, definition);
}

#[test]
fn a_generated_item_body_uses_a_def_site_private_type() {
    let source = "macro make -> item { () => {\n\
                      struct Widget { x: i32 }\n\
                      func #build() -> Widget { Widget { x: 1 } }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { let widget = build(); widget.x }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_public_signature_cannot_leak_a_private_type() {
    let fixture = Fixture::new(
        "macro make -> item { () => {\n\
             struct Widget { x: i32 }\n\
             public func #build() -> Widget { Widget { x: 1 } }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E3100", "exposes the non-public type `Widget`");
}

#[test]
fn a_generated_impl_obeys_coherence() {
    let fixture = Fixture::new(
        "trait Marker {}\n\
         struct Point {}\n\
         macro first -> item { () => { impl Marker for Point {} } }\n\
         macro second -> item { () => { impl Marker for Point {} } }\n\
         first!();\n\
         second!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        fixture
            .codes()
            .iter()
            .any(|code| code == "E2021" || code == "E2058"),
        "two identical generated impls conflict: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_generated_method_is_callable() {
    let source = "macro make -> item { () => {\n\
                      struct #Point { x: i32 }\n\
                      impl Point { func #measure() -> i32 { 3 } }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { (Point { x: 1 }).measure() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_variant_is_constructible() {
    let source = "macro make -> item { () => { enum #Mode { #On, #Off } } }\n\
                  make!();\n\
                  func main() -> i32 { let mode = Mode::On; 0 }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_field_is_nominal() {
    let source = "macro make -> item { () => { struct #Point { #x: i32 } } }\n\
                  make!();\n\
                  func main() -> i32 { let point = Point { x: 1 }; point.x }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_test_is_discovered() {
    let fixture = Fixture::new(
        "macro make -> item { () => { @test func generated_check() {} } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let hir = fixture.lower_package_with_cfg(CfgEnvironment {
        test: true,
        ..CfgEnvironment::default()
    });
    fixture.assert_clean();

    let check = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Function && fixture.symbol(data.name) == "generated_check"
        })
        .map(|(definition, _)| definition)
        .expect("the generated test exists");
    assert!(
        hir.is_test(check),
        "the harness discovers the generated test"
    );
}

#[test]
fn a_generated_bench_is_discovered() {
    let fixture = Fixture::new(
        "macro make -> item { () => { @bench func generated_bench() {} } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let hir = fixture.lower_package_with_cfg(CfgEnvironment {
        bench: true,
        ..CfgEnvironment::default()
    });
    fixture.assert_clean();

    let bench = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Function && fixture.symbol(data.name) == "generated_bench"
        })
        .map(|(definition, _)| definition)
        .expect("the generated benchmark exists");
    assert!(
        hir.definitions().is_bench(bench),
        "the harness discovers the generated benchmark"
    );
}

#[test]
fn a_generated_deprecated_item_warns() {
    let source = "macro make -> item { () => {\n\
                      @deprecated(since: \"1.0\") func #old() -> i32 { 1 }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { old() }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();

    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("deprecated")),
        "expected a deprecation warning, got {:?}",
        fixture
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_generated_track_caller_function_is_valid() {
    let source = "macro make -> item { () => {\n\
                      @track_caller func #checker() -> i32 { 1 }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { checker() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_impl_binds_the_parameters_it_declares() {
    // The generated impl names its own `T`: the parameter carries the template's
    // context, so the method body the template wrote finds it.
    let source = "struct Pair<T> { left: T, right: T }\n\
                  macro make -> item { () => {\n\
                      impl<T> Pair<T> { func size(self: *Pair<T>) -> i64 { 0 } }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { 0 }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_extern_item_is_valid() {
    let source = "macro make -> item { () => {\n\
                      extern \"c\" { func #abs(value: i32) -> i32; }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { unsafe { abs(-1) } }";
    let _ = lower_clean(source);
}
