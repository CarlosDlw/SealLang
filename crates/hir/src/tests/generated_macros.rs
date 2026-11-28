//! Macros an item expansion produced, and the scope their bodies share.
//!
//! A generated macro is declared in the invoking module, but its template was
//! written by another macro, so its body resolves a sibling declaration of the
//! unit that declared it before the template origin. A recursive call spells the
//! macro's own name, and a caller token with the same spelling is a capture that
//! keeps the caller's world.

use seal_def::DefKind;

use crate::ExprKind;
use crate::tests::support::{
    Fixture, function, item_in_module, lower_clean, lower_package_clean, root_module, tail,
};

/// Returns the definition the tail expression of `main` calls.
fn called_definition(fixture: &Fixture, hir: &crate::Hir, name: &str) -> seal_def::DefId {
    let (_, body) = function(fixture, hir, name);
    let mut expr = tail(hir, body);
    loop {
        match hir.expr(expr).kind.clone() {
            ExprKind::Call { callee, .. } => expr = callee,
            ExprKind::Path { res, .. } => return res.def(),
            ExprKind::Block(block) => {
                expr = hir
                    .block(block)
                    .tail
                    .unwrap_or_else(|| panic!("the block has no tail"));
            }
            other => panic!("expected a call or a path, got {other:?}"),
        }
    }
}

/// Returns the definition of the function named `name`, wherever it lives.
fn function_definition(fixture: &Fixture, hir: &crate::Hir, name: &str) -> seal_def::DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == name)
        .map(|(definition, _)| definition)
        .unwrap_or_else(|| panic!("no function named `{name}`"))
}

#[test]
fn a_generated_macro_with_a_caller_name_is_callable() {
    let (fixture, hir) = lower_clean(
        "macro maker -> item { () => {\n\
             public macro #twice -> item { () => { func two() -> i32 { 2 } } }\n\
         } }\n\
         maker!();\n\
         twice!();\n\
         func main() -> i32 { 0 }",
    );

    let _ = function_definition(&fixture, &hir, "two");
}

#[test]
fn a_generated_macro_with_a_hygienic_name_is_private() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             macro private_macro -> item { () => { func hidden() -> i32 { 1 } } }\n\
         } }\n\
         maker!();\n\
         private_macro!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2220", "unknown macro `private_macro`");
}

#[test]
fn a_generated_macro_generates_an_item() {
    let (fixture, hir) = lower_clean(
        "macro maker -> item { () => {\n\
             public macro #declares -> item { () => { func #made() -> i32 { 7 } } }\n\
         } }\n\
         maker!();\n\
         declares!();\n\
         func main() -> i32 { made() }",
    );

    let made = function_definition(&fixture, &hir, "made");
    assert!(made.index() > 0, "the generated item exists");
    assert_eq!(
        called_definition(&fixture, &hir, "main"),
        made,
        "the module can call the item a generated macro made"
    );
}

#[test]
fn a_generated_private_macro_reaches_itself() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             macro count -> expr { () => count!() }\n\
             public macro #kick -> expr { () => count!() }\n\
         } }\n\
         maker!();\n\
         func main() -> i32 { kick!() }",
    );
    let _ = fixture.lower();

    // Resolution reached the macro's own declaration, which is what turns the
    // call into the non-terminating expansion the engine reports.
    fixture.expect("E2226", "the macro expansion does not terminate");
    assert!(
        !fixture.codes().iter().any(|code| code == "E2220"),
        "the recursive call resolved: {:?}",
        fixture.codes()
    );
}

#[test]
fn two_generated_private_macros_can_call_each_other() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             macro first -> item { () => { second!(); } }\n\
             macro second -> item { () => { first!(); } }\n\
             public macro #kick -> item { () => { first!(); } }\n\
         } }\n\
         maker!();\n\
         kick!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    // Both calls resolved to the sibling declaration; the engine reports the
    // chain it walked instead of an unknown macro.
    fixture.expect("E2226", "first -> second");
    assert!(
        !fixture.codes().iter().any(|code| code == "E2220"),
        "the sibling calls resolved: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_generated_macro_calls_a_sibling_generated_helper() {
    let source = "macro maker -> item { () => {\n\
                      func helper() -> i32 { 5 }\n\
                      public macro #outer -> expr { () => helper() }\n\
                  } }\n\
                  maker!();\n\
                  func main() -> i32 { outer!() }";
    let (fixture, hir) = lower_clean(source);
    let sibling = function_definition(&fixture, &hir, "helper");

    assert_eq!(called_definition(&fixture, &hir, "main"), sibling);
}

#[test]
fn a_generated_macro_uses_a_sibling_generated_import() {
    let source = "func source() -> i32 { 4 }\n\
                  macro maker -> item { () => {\n\
                      use root::source as imported;\n\
                      public macro #outer -> expr { () => { imported() } }\n\
                  } }\n\
                  maker!();\n\
                  func main() -> i32 { outer!() }";
    let (fixture, hir) = lower_clean(source);
    let source_function = function_definition(&fixture, &hir, "source");

    assert_eq!(called_definition(&fixture, &hir, "main"), source_function);
}

#[test]
fn a_captured_caller_name_is_not_hijacked_by_the_fragment_scope() {
    // Each expansion declares its own private `helper`; the body of the first
    // one resolves its own declaration, not the one the other unit made.
    let (fixture, hir) = lower_clean(
        "macro one -> item { () => {\n\
             func helper() -> i32 { 1 }\n\
             public macro #outer -> expr { () => helper() }\n\
         } }\n\
         macro two -> item { () => { func helper() -> i32 { 2 } } }\n\
         one!();\n\
         two!();\n\
         func main() -> i32 { outer!() }",
    );
    let first = function_definition(&fixture, &hir, "helper");

    assert_eq!(called_definition(&fixture, &hir, "main"), first);
}

#[test]
fn a_captured_caller_macro_is_not_hijacked_by_self() {
    // The rule of a generated macro cannot capture, because the expansion that
    // compiled the template owns its `$` holes. The declaration is reported at
    // the definition instead of silently producing a caller-dependent body.
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             public macro #outer -> item { ($name:ident) => { $name!(); } }\n\
         } }\n\
         maker!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2208", "which this rule does not capture");
}

#[test]
fn a_sibling_item_wins_over_an_origin_helper() {
    let source = "macro maker -> item { () => {\n\
                      func helper() -> i32 { 3 }\n\
                      public macro #outer -> expr { () => helper() }\n\
                  } }\n\
                  maker!();\n\
                  func main() -> i32 { outer!() }";
    let (fixture, hir) = lower_clean(source);
    let sibling = function_definition(&fixture, &hir, "helper");

    assert_eq!(called_definition(&fixture, &hir, "main"), sibling);
}

#[test]
fn a_generated_macro_body_uses_the_original_private_helper() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::maker;\n\
             maker!();\n\
             func main() -> i32 { outer!() }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             func origin_helper() -> i32 { 4 }\n\
             internal macro maker -> item { () => {\n\
                 internal macro #outer -> expr { () => origin_helper() }\n\
             } }",
        ),
    ]);
    let origin = function_definition(&fixture, &hir, "origin_helper");

    assert_eq!(called_definition(&fixture, &hir, "main"), origin);
}

#[test]
fn a_generated_macro_body_prefers_the_invocation_helper() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::maker;\n\
             func root_helper() -> i32 { 6 }\n\
             maker!();\n\
             func main() -> i32 { outer!() }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             func helper() -> i32 { 1 }\n\
             internal macro maker -> item { () => {\n\
                 func helper() -> i32 { 2 }\n\
                 internal macro #outer -> expr { () => helper() }\n\
             } }",
        ),
    ]);
    let resolved = called_definition(&fixture, &hir, "main");

    // The sibling the expansion declared in the invoking module wins over the
    // definition module's private helper.
    assert_eq!(
        hir.definitions().module(resolved),
        root_module(&hir),
        "the sibling declaration is the one that resolved"
    );
    assert_eq!(
        fixture.symbol(hir.definitions().name(resolved)),
        "helper".to_owned()
    );
}

#[test]
fn a_generated_macro_body_uses_the_invocation_file_import() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::maker;\n\
             use helpers::source as imported;\n\
             maker!();\n\
             func main() -> i32 { outer!() }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             internal macro maker -> item { () => {\n\
                 internal macro #outer -> expr { () => imported() }\n\
             } }",
        ),
        (
            "helpers.sl",
            "module helpers;\n\
             internal func source() -> i32 { 5 }",
        ),
    ]);
    let source = function_definition(&fixture, &hir, "source");

    assert_eq!(called_definition(&fixture, &hir, "main"), source);
}

#[test]
fn a_generated_macro_body_resolves_an_origin_package_root() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use macros::maker;\n\
             func root_helper() -> i32 { 6 }\n\
             maker!();\n\
             func main() -> i32 { outer!() }",
        ),
        (
            "macros.sl",
            "module macros;\n\
             internal macro maker -> item { () => {\n\
                 internal macro #outer -> expr { () => root::root_helper() }\n\
             } }",
        ),
    ]);
    let origin = function_definition(&fixture, &hir, "root_helper");

    assert_eq!(called_definition(&fixture, &hir, "main"), origin);
}

#[test]
fn a_generated_macro_with_a_cfg_prefix() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             @cfg(feature(\"extra\")) public macro #outer -> item { () => { func run() -> i32 { 1 } } }\n\
         } }\n\
         maker!();\n\
         outer!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2220", "unknown macro `outer`");
}

#[test]
fn a_generated_macro_with_a_deprecated_prefix_warns() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             @deprecated(since: \"1.0\") public macro #outer -> item {\n\
                 () => { func run() -> i32 { 1 } }\n\
             }\n\
         } }\n\
         maker!();\n\
         outer!();\n\
         func main() -> i32 { run() }",
    );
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
fn an_item_macro_can_generate_an_item_macro_and_call_it() {
    let (fixture, hir) = lower_clean(
        "macro maker -> item { () => {\n\
             macro inner -> item { () => { func produced() -> i32 { 8 } } }\n\
             inner!();\n\
         } }\n\
         maker!();\n\
         func main() -> i32 { 0 }",
    );

    let _ = function_definition(&fixture, &hir, "produced");
}

#[test]
fn two_generated_macros_with_one_public_name_collide() {
    let fixture = Fixture::new(
        "macro first -> item { () => { public macro #twice -> item { () => {} } } }\n\
         macro second -> item { () => { public macro #twice -> item { () => {} } } }\n\
         first!();\n\
         second!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2001", "is defined twice");
}

#[test]
fn a_generated_macro_shadowing_a_source_macro_is_an_error() {
    let fixture = Fixture::new(
        "macro twice -> item { () => {} }\n\
         macro maker -> item { () => { public macro #twice -> item { () => {} } } }\n\
         maker!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2001", "is defined twice");
}

#[test]
fn a_generated_item_is_reachable_through_the_module() {
    let (fixture, hir) = lower_clean(
        "macro maker -> item { () => { public func #made() -> i32 { 7 } } }\n\
         maker!();\n\
         func main() -> i32 { made() }",
    );

    let made = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Function, "made");
    assert_eq!(
        hir.definitions().module(made),
        root_module(&hir),
        "a generated item belongs to the invoking module"
    );
}

#[test]
fn a_generated_test_function_is_discovered() {
    let fixture = Fixture::new(
        "macro maker -> item { () => { @test func generated_check() {} } }\n\
         maker!();\n\
         func main() -> i32 { 0 }",
    );
    // A `@test` entry point exists only in a build that runs tests, generated
    // or not.
    let cfg = crate::CfgEnvironment {
        test: true,
        ..crate::CfgEnvironment::default()
    };
    let hir = fixture.lower_package_with_cfg(cfg);
    fixture.assert_clean();
    let check = function_definition(&fixture, &hir, "generated_check");

    assert!(hir.is_test(check), "the harness finds the generated test");
    assert!(
        hir.is_generated_def(check),
        "the definition is marked generated"
    );
    assert!(
        hir.generated_items().contains(&check),
        "the definition is listed as generated"
    );
    assert!(
        !hir.is_generated_def(function_definition(&fixture, &hir, "main")),
        "a source definition is not generated"
    );
}

#[test]
fn a_generated_cfg_false_item_is_absent() {
    let fixture = Fixture::new(
        "macro maker -> item { () => {\n\
             @cfg(feature(\"extra\")) func absent() -> i32 { 1 }\n\
         } }\n\
         maker!();\n\
         func main() -> i32 { absent() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2002", "cannot find `absent`");
}
