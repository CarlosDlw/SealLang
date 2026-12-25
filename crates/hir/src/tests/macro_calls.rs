//! Macro call expansion.
//!
//! A call is replaced by what its rule produces: the engine emits tokens, the
//! parser builds a fragment, and lowering lowers the fragment in the call's
//! place. These tests cover each position, a captured input, repetitions, the
//! diagnostics of a call that cannot be expanded, and an expansion that calls
//! another macro.

use crate::{ExprKind, PatternKind, Res, StmtKind};

use seal_ast::MacroKind;
use seal_def::DefKind;
use seal_ty::TyKind;

use super::support::{
    Fixture, PackageSpec, assert_invariants, child_module, function, item_in_module, lower_clean,
    lower_package_clean, path_res, root_module, tail,
};

fn first_let(body: &crate::Body) -> crate::HirStmtId {
    *body
        .block(body.root)
        .statements
        .first()
        .expect("the body starts with a statement")
}

#[test]
fn an_expression_macro_expands_to_its_template() {
    let source = "macro doubled -> expr { ($value:expr) => $value + $value }\n\
                  func main() -> i32 { doubled!(1) }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_captured_expression_is_lowered_at_the_call() {
    let source = "macro identity -> expr { ($value:expr) => $value }\n\
                  func main() -> i32 { let answer = 42; identity!(answer) }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = first_let(main);
    let StmtKind::Let { pattern, .. } = main.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let PatternKind::Binding { def, .. } = &main.pattern(pattern).kind else {
        panic!("the let pattern is a simple binding");
    };
    assert!(matches!(
        path_res(main, tail(main)),
        Res::Local(resolved) if resolved == *def
    ));
}

#[test]
fn a_shorthand_field_inside_a_macro_uses_the_field_token_context() {
    let source = "struct Point { x: i32, twice: i32 }\n\
                  macro make -> expr {\n\
                    () => {\n\
                      let x = 21;\n\
                      let twice = x + x;\n\
                      Point { x, twice }\n\
                    }\n\
                  }\n\
                  func main() -> Point { make!() }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let ExprKind::Block(block) = main.expr(tail(main)).kind.clone() else {
        panic!("the template expands to a block");
    };
    let block = main.block(block);
    let ExprKind::Struct { fields, .. } = main
        .expr(block.tail.expect("the block ends in a literal"))
        .kind
        .clone()
    else {
        panic!("the template tail is a struct literal");
    };
    assert_eq!(fields.len(), 2);
    for (_, value) in fields {
        assert!(
            matches!(
                main.expr(value).kind,
                ExprKind::Path {
                    res: Res::Local(_),
                    ..
                }
            ),
            "the shorthand value resolves the template local"
        );
    }
}

#[test]
fn a_repetition_expands_once_per_captured_element() {
    let source = "macro array -> expr { ($($element:expr),*) => [$($element),*] }\n\
                  func main() -> i32 { let values = array!(1, 2, 3); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = first_let(main);
    let StmtKind::Let { init, .. } = &main.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Array { elements } = &main.expr(init.expect("an initializer")).kind else {
        panic!("the template is an array literal");
    };
    assert_eq!(elements.len(), 3);
}

#[test]
fn a_type_macro_expands_in_an_annotation() {
    let source = "macro int -> ty { () => i32 }\n\
                  func main() -> i32 { let value: int!() = 0; value }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = first_let(main);
    let StmtKind::Let { ty, .. } = &main.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    assert_eq!(*ty, Some(hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)));
}

#[test]
fn a_pattern_macro_expands_in_a_match_arm() {
    let source = "macro any -> pat { () => _ }\n\
                  func main() -> i32 { match 1 { any!() => 0 } }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let ExprKind::Match { arms, .. } = &main.expr(tail(main)).kind else {
        panic!("the tail is a match");
    };
    assert!(matches!(
        main.pattern(arms[0].pattern).kind,
        PatternKind::Wildcard
    ));
}

#[test]
fn a_statement_macro_splices_its_statements_into_the_block() {
    let source = "macro two_values -> stmt { () => { let a = 1; let b = 2; } }\n\
                  func main() -> i32 { two_values!(); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    assert_eq!(
        main.block(main.root).statements.len(),
        2,
        "both declarations are spliced into the block"
    );
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Lit(_)));
}

#[test]
fn a_statement_macro_binding_is_private_to_the_template() {
    let source = "macro one -> stmt { () => { let inner = 1; } }\n\
                  func main() -> i32 { { one!(); inner } }";
    let fixture = Fixture::new(source);
    let hir = fixture.lower();

    // The declaration lands in the block, but it was written by the template,
    // so a caller's `inner` does not see it.
    fixture.expect("E2002", "cannot find `inner` in this scope");
    let (_, main) = function(&fixture, &hir, "main");
    let ExprKind::Block(block) = &main.expr(tail(main)).kind else {
        panic!("the tail is a block");
    };
    assert_eq!(main.block(*block).statements.len(), 1);
}

#[test]
fn a_capture_keeps_the_callers_binding_despite_a_template_binding() {
    // The template binds `tmp` in its own context and then splices the captured
    // `tmp`. The capture was written at the call site, so it must name the
    // caller's binding, not the template's.
    let source = "macro with_tmp -> expr { ($value:expr) => { let tmp = 99; $value } }\n\
                  func main() -> i32 { let tmp = 1; let pair = (with_tmp!(tmp), tmp); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = main
        .block(main.root)
        .statements
        .get(1)
        .copied()
        .expect("the pair binding is the second statement");
    let StmtKind::Let { init, .. } = &main.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Tuple { elements } = &main.expr(init.expect("an initializer")).kind else {
        panic!("the initializer is a tuple");
    };
    let ExprKind::Block(block) = &main.expr(elements[0]).kind else {
        panic!("the expanded template is a block");
    };
    let Res::Local(from_expansion) = path_res(
        main,
        main.block(*block).tail.expect("the capture is the tail"),
    ) else {
        panic!("the captured reference is a local");
    };
    let Res::Local(from_call_site) = path_res(main, elements[1]) else {
        panic!("the call-site reference is a local");
    };
    assert_eq!(
        from_expansion, from_call_site,
        "both references must name the caller's binding"
    );
}

#[test]
fn a_pattern_binding_from_a_template_is_private_to_it() {
    // The arm binds `value` inside the template, in the definition's context.
    // The arm's own `value` names that binding; the caller's `value` must keep
    // naming the caller's binding.
    let source = "macro pick -> expr { () => match 1 { value => value } }\n\
                  func main() -> i32 { let value = 9; let pair = (pick!(), value); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = main
        .block(main.root)
        .statements
        .get(1)
        .copied()
        .expect("the pair binding is the second statement");
    let StmtKind::Let { init, .. } = &main.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Tuple { elements } = &main.expr(init.expect("an initializer")).kind else {
        panic!("the initializer is a tuple");
    };
    let ExprKind::Match { arms, .. } = &main.expr(elements[0]).kind else {
        panic!("the first element is the expanded match");
    };
    let Res::Local(arm_binding) = path_res(main, arms[0].body) else {
        panic!("the arm body references its binding");
    };
    let Res::Local(caller_binding) = path_res(main, elements[1]) else {
        panic!("the caller reference is a local");
    };
    assert_ne!(
        arm_binding, caller_binding,
        "the template binding must not be the caller's binding"
    );
}

#[test]
fn an_expansion_is_recorded_with_its_context_and_trace() {
    let (fixture, hir) =
        lower_clean("macro one -> expr { () => 1 }\nfunc main() -> i32 { one!() }");

    assert_eq!(hir.expansions().len(), 1, "one call, one expansion");
    let record = &hir.expansions()[0];
    assert_eq!(record.kind, MacroKind::Expr);
    assert_ne!(
        record.ctx,
        seal_symbol::SyntaxContextId::ROOT,
        "template tokens carry the definition's context"
    );
    assert_eq!(hir.expansions_of(record.definition).count(), 1);
    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Lit(_)));
}

#[test]
fn an_unknown_macro_is_reported_and_lowers_to_an_error() {
    let fixture = Fixture::new("func main() -> i32 { missing!() }");
    let hir = fixture.lower();

    fixture.expect("E2220", "unknown macro `missing`");
    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Error));
}

#[test]
fn a_call_in_the_wrong_position_is_reported() {
    let source = "macro text -> expr { () => 0 }\n\
                  func main() -> i32 { let value: text!() = 0; 0 }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();

    fixture.expect("E2221", "a `expr` macro cannot be used as a type");
}

#[test]
fn an_item_macro_cannot_be_used_as_an_expression() {
    let source = "macro item_only -> item { () => { const X: i32 = 0; } }\n\
                  func main() -> i32 { item_only!() }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();

    fixture.expect("E2221", "cannot be used as an expression");
}

#[test]
fn a_call_with_no_matching_rule_is_reported() {
    let source = "macro only_zero -> expr { (0) => { 0 } }\n\
                  func main() -> i32 { only_zero!(1) }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();

    fixture.expect("E2222", "");
}

#[test]
fn an_expansion_can_call_another_macro() {
    let source = "macro one -> expr { () => 1 }\n\
                  macro two -> expr { () => one!() + one!() }\n\
                  func main() -> i32 { two!() }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

/// A package that exports one macro, plus one caller package.
fn macro_package(files: &'static [(&'static str, &'static str)]) -> Fixture {
    Fixture::from_packages(&[
        PackageSpec {
            name: "maths",
            files: &[(
                "maths.sl",
                "public macro doubled -> expr { ($value:expr) => $value + $value }",
            )],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files,
            exposed: &[],
            dependencies: &[("maths", 0)],
        },
    ])
}

#[test]
fn a_macro_is_imported_with_use() {
    let fixture = macro_package(&[(
        "main.sl",
        "use maths::doubled;\nfunc main() -> i32 { doubled!(2) }",
    )]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_glob_imports_every_macro() {
    let fixture = macro_package(&[(
        "main.sl",
        "use maths::*;\nfunc main() -> i32 { doubled!(2) }",
    )]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_qualified_call_resolves_in_its_module() {
    let fixture = macro_package(&[("main.sl", "func main() -> i32 { maths::doubled!(2) }")]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_body_path_resolves_beside_the_definition() {
    // `helper` exists only in `tools`; the call is written by the template, so
    // it must be resolved in the definition's module, not in `main`'s.
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "func main() -> i32 { tools::doubled!(2) }"),
        (
            "tools.sl",
            "module tools;\n\
             internal func helper() -> i32 { 1 }\n\
             internal macro doubled -> expr { ($value:expr) => $value + helper() }",
        ),
    ]);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_body_path_uses_the_definition_files_imports() {
    // `helper` is imported in `tools.sl` only. The template was written in that
    // file, so its `use` must apply even when the call sits in `main.sl`.
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "func main() -> i32 { tools::call!() }"),
        (
            "shared.sl",
            "module shared;\ninternal func helper() -> i32 { 1 }",
        ),
        (
            "tools.sl",
            "module tools;\n\
             use shared::helper;\n\
             internal macro call -> expr { () => helper() }",
        ),
    ]);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Call { .. }));
}

#[test]
fn a_body_path_uses_the_definition_package_prelude() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "stem",
            files: &[
                (
                    "helpers.sl",
                    "module helpers;\npublic func origin() -> i32 { 1 }",
                ),
                (
                    "api.sl",
                    "module api;\npublic macro value -> expr { () => origin() }",
                ),
            ],
            exposed: &["helpers", "api"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[(
                "main.sl",
                "use stem::api::value;\nfunc main() -> i32 { value!() }",
            )],
            exposed: &[],
            dependencies: &[("stem", 0)],
        },
    ]);
    let hir = fixture.lower_packages_with_prelude(0, 0, "helpers");
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Call { .. }));
}

#[test]
fn a_body_struct_literal_resolves_beside_the_definition() {
    // A struct literal in a template names a type in the definition package.
    // The caller has no `shape` module, so lowering the literal at the call
    // site would report a missing type instead of binding the definition one.
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "stem",
            files: &[
                (
                    "shape.sl",
                    "module shape;\n\
                     public struct Value { public field: i32 }\n\
                     public func helper() -> i32 { 1 }",
                ),
                (
                    "api.sl",
                    "module api;\n\
                     public macro make -> expr { () => { let value = shape::Value { field: shape::helper() }; value.field } }",
                ),
            ],
            exposed: &["shape", "api"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[(
                "main.sl",
                "use stem::api::make;\nfunc main() -> i32 { make!() }",
            )],
            exposed: &[],
            dependencies: &[("stem", 0)],
        },
    ]);
    let _hir = fixture.lower_packages();
    fixture.assert_clean();
}

#[test]
fn a_body_path_checks_visibility_at_the_definition() {
    // Both modules declare a private `helper`. The template must bind the one
    // it can see from `tools`, which is also visible there, not the caller's.
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "private func helper() -> i32 { 2 }\n\
             func main() -> i32 { tools::call!() }",
        ),
        (
            "tools.sl",
            "module tools;\n\
             private func helper() -> i32 { 1 }\n\
             internal macro call -> expr { () => helper() }",
        ),
    ]);

    let tools = child_module(&hir, &fixture, root_module(&hir), "tools");
    let tools_helper = item_in_module(&hir, &fixture, tools, DefKind::Function, "helper");
    let (_, main) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = main.expr(tail(main)).kind else {
        panic!("the template is a call");
    };
    assert!(matches!(
        path_res(main, callee),
        Res::Function(definition) if definition == tools_helper
    ));
}

#[test]
fn a_caller_path_does_not_see_definition_private_items() {
    // The caller keeps its own site: a path it writes is still checked against
    // the caller's module.
    let fixture = Fixture::package(&[
        ("main.sl", "func main() -> i32 { tools::hidden() }"),
        (
            "tools.sl",
            "module tools;\nprivate func hidden() -> i32 { 1 }",
        ),
    ]);
    let _ = fixture.lower_package();

    fixture.expect("E2072", "not visible here");
}

#[test]
fn a_nested_call_keeps_the_enclosing_context() {
    // `middle` is private to `tools` and is called from `outer`'s template. Its
    // own body must still resolve `helper` beside the definition.
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "func main() -> i32 { tools::outer!() }"),
        (
            "tools.sl",
            "module tools;\n\
             func helper() -> i32 { 1 }\n\
             macro middle -> expr { () => helper() }\n\
             internal macro outer -> expr { () => middle!() }",
        ),
    ]);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Call { .. }));
    assert_eq!(
        hir.expansions().len(),
        2,
        "the call expands `outer`, whose body expands `middle`"
    );
}

#[test]
fn a_generic_parameter_is_keyed_by_context() {
    // A captured type keeps the caller's context and must name the caller's
    // `T`; a `T` written by the template must not find it.
    let source = "macro annotate -> expr { ($ty:ty, $value:expr) => { let local: $ty = $value; local } }\n\
                  func identity<T>(value: T) -> T { annotate!(T, value) }";
    let _ = lower_clean(source);

    let fixture = Fixture::new(
        "macro literal -> expr { ($value:expr) => { let local: T = $value; local } }\n\
         func identity<T>(value: T) -> T { literal!(value) }",
    );
    let _ = fixture.lower();
    fixture.expect("E2055", "the type parameter `T` is not in scope here");
}

#[test]
fn nested_calls_share_the_token_budget() {
    let fixture = Fixture::new(
        "macro grow -> expr { ($($token:tt)*) => { grow!($($token)* $($token)*) } }\n\
         func main() -> i32 { grow!(a) }",
    );
    let _ = fixture.lower();

    fixture.expect("E2225", "");
}

#[test]
fn nested_calls_share_the_depth_limit() {
    let fixture = Fixture::new(
        "macro count -> expr { ($($token:tt)*) => { count!($($token)* x) } }\n\
         func main() -> i32 { count!() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2224", "levels deep");
}

#[test]
fn a_nested_cycle_is_e2226() {
    let fixture = Fixture::new(
        "macro a -> expr { ($($token:tt)*) => { b!($($token)*) } }\n\
         macro b -> expr { ($($token:tt)*) => { a!($($token)*) } }\n\
         func main() -> i32 { a!() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2226", "does not terminate");
}

#[test]
fn a_deprecated_macro_warns_at_the_call_site() {
    let fixture = Fixture::new(
        "@deprecated(since: \"0.2.0\")\n\
         macro old -> expr { () => 1 }\n\
         func main() -> i32 { old!() }",
    );
    let _ = fixture.lower();

    assert!(
        fixture.diagnostics().iter().any(|diagnostic| diagnostic
            .message()
            .contains("`old` is deprecated since 0.2.0")),
        "the call site reports the deprecation: {:?}",
        fixture.diagnostics()
    );
}

#[test]
fn a_cfg_disabled_macro_definition_is_absent() {
    let fixture = Fixture::new(
        "@cfg(feature(\"off\"))\n\
         macro hidden -> expr { () => 1 }\n\
         func main() -> i32 { hidden!() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2220", "unknown macro `hidden`");
}

#[test]
fn a_stmt_macro_in_tail_position_leaves_unit() {
    let (fixture, hir) = lower_clean(
        "macro declare -> stmt { () => { let inner = 1; } }\n\
         func main() { { declare!() } }",
    );

    let (_, main) = function(&fixture, &hir, "main");
    let Some(expression) = main.block(main.root).tail else {
        panic!("the inner block is the tail");
    };
    let ExprKind::Block(block) = main.expr(expression).kind else {
        panic!("the tail is a block");
    };
    assert_eq!(main.block(block).statements.len(), 1);
    assert_eq!(
        main.block(block).tail,
        None,
        "the spliced statements leave no tail"
    );
}

#[test]
fn a_macro_and_a_module_may_share_a_name() {
    let (_fixture, _hir) = lower_package_clean(&[
        (
            "main.sl",
            "macro tools -> expr { () => 1 }\n\
             func main() -> i32 { tools!() + tools::helper() }",
        ),
        (
            "tools.sl",
            "module tools;\ninternal func helper() -> i32 { 1 }",
        ),
    ]);
}

#[test]
fn use_of_a_module_binds_module_and_macro() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::tools;\nfunc main() -> i32 { tools::doubled!(2) + tools::helper() }",
        ),
        (
            "tools.sl",
            "module app::tools;\n\
             internal func helper() -> i32 { 1 }\n\
             internal macro doubled -> expr { ($value:expr) => $value + $value }",
        ),
    ]);

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_public_reexport_chains_a_macro() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "stem",
            files: &[
                ("api.sl", "module api;\npublic use inner::doubled;"),
                (
                    "inner.sl",
                    "module inner;\npublic macro doubled -> expr { ($value:expr) => $value + $value }",
                ),
            ],
            exposed: &["api", "inner"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[(
                "main.sl",
                "use stem::api::doubled;\nfunc main() -> i32 { doubled!(2) }",
            )],
            exposed: &[],
            dependencies: &[("stem", 0)],
        },
    ]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn const_generic_parameters_survive_macro_expansion_and_keep_contexts() {
    let (fixture, hir) = lower_clean(
        "macro keep -> expr { ($value:expr) => $value }\n\
         macro buffer_decl -> item { () => { struct Buffer<const N: usize> { data: [u8; N] } } }\n\
         buffer_decl!();\n\
         func len<const N: usize>() -> usize { keep!(N) }",
    );
    let (owner, body) = function(&fixture, &hir, "len");
    let symbol = fixture.interner.intern("N");
    let param = hir
        .generics(owner)
        .expect("len has generics")
        .param_by_name(symbol)
        .and_then(|param| param.const_param())
        .expect("len declares N");
    assert!(matches!(
        path_res(body, tail(body)),
        Res::ConstParam { param: found, .. } if found == param
    ));
    let buffer = item_in_module(&hir, &fixture, root_module(&hir), DefKind::Struct, "Buffer");
    let adt = hir.adt(buffer).expect("Buffer has an aggregate");
    let TyKind::Array { length, .. } = hir.ty_ctxt().kind(hir.ty_ctxt().adt(adt).fields[0].ty)
    else {
        panic!("expected [u8; N]");
    };
    let buffer_n = hir
        .generics(buffer)
        .expect("Buffer has generics")
        .param_by_name(symbol)
        .and_then(|param| param.const_param())
        .expect("Buffer declares N");
    assert_eq!(length, seal_ty::ConstArg::Param(buffer_n));
    assert_invariants(&fixture, &hir);

    let fixture = Fixture::new(
        "macro template_n -> expr { () => N }\n\
         func caller<const N: usize>() -> usize { template_n!() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2002", "cannot find");
}

#[test]
fn a_prelude_macro_is_in_scope() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "stem",
            files: &[(
                "prelude.sl",
                "module prelude;\npublic macro doubled -> expr { ($value:expr) => $value + $value }",
            )],
            exposed: &["prelude"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[("main.sl", "func main() -> i32 { doubled!(2) }")],
            exposed: &[],
            dependencies: &[("stem", 0)],
        },
    ]);
    let hir = fixture.lower_packages_with_prelude(1, 0, "prelude");
    fixture.assert_clean();

    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(
        main.expr(tail(main)).kind,
        ExprKind::Binary { .. }
    ));
}
