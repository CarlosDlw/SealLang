//! Macro call expansion.
//!
//! A call is replaced by what its rule produces: the engine emits tokens, the
//! parser builds a fragment, and lowering lowers the fragment in the call's
//! place. These tests cover each position, a captured input, repetitions, the
//! diagnostics of a call that cannot be expanded, and an expansion that calls
//! another macro.

use crate::{ExprKind, PatternKind, Res, StmtKind};

use seal_ast::MacroKind;

use super::support::{Fixture, PackageSpec, function, lower_clean, path_res, tail};

fn first_let(hir: &crate::Hir, body: &crate::Body) -> crate::HirStmtId {
    *hir.block(body.root)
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
        hir.expr(tail(&hir, main)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_captured_expression_is_lowered_at_the_call() {
    let source = "macro identity -> expr { ($value:expr) => $value }\n\
                  func main() -> i32 { let answer = 42; identity!(answer) }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = first_let(&hir, main);
    let StmtKind::Let { local, .. } = hir.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    assert!(matches!(
        path_res(&hir, tail(&hir, main)),
        Res::Local(resolved) if resolved == local
    ));
}

#[test]
fn a_repetition_expands_once_per_captured_element() {
    let source = "macro array -> expr { ($($element:expr),*) => [$($element),*] }\n\
                  func main() -> i32 { let values = array!(1, 2, 3); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let statement = first_let(&hir, main);
    let StmtKind::Let { init, .. } = &hir.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Array { elements } = &hir.expr(init.expect("an initializer")).kind else {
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
    let statement = first_let(&hir, main);
    let StmtKind::Let { ty, .. } = &hir.stmt(statement).kind else {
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
    let ExprKind::Match { arms, .. } = &hir.expr(tail(&hir, main)).kind else {
        panic!("the tail is a match");
    };
    assert!(matches!(
        hir.pattern(arms[0].pattern).kind,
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
        hir.block(main.root).statements.len(),
        2,
        "both declarations are spliced into the block"
    );
    assert!(matches!(hir.expr(tail(&hir, main)).kind, ExprKind::Lit(_)));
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
    let ExprKind::Block(block) = &hir.expr(tail(&hir, main)).kind else {
        panic!("the tail is a block");
    };
    assert_eq!(hir.block(*block).statements.len(), 1);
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
    let statement = hir
        .block(main.root)
        .statements
        .get(1)
        .copied()
        .expect("the pair binding is the second statement");
    let StmtKind::Let { init, .. } = &hir.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Tuple { elements } = &hir.expr(init.expect("an initializer")).kind else {
        panic!("the initializer is a tuple");
    };
    let ExprKind::Block(block) = &hir.expr(elements[0]).kind else {
        panic!("the expanded template is a block");
    };
    let Res::Local(from_expansion) = path_res(
        &hir,
        hir.block(*block).tail.expect("the capture is the tail"),
    ) else {
        panic!("the captured reference is a local");
    };
    let Res::Local(from_call_site) = path_res(&hir, elements[1]) else {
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
    let statement = hir
        .block(main.root)
        .statements
        .get(1)
        .copied()
        .expect("the pair binding is the second statement");
    let StmtKind::Let { init, .. } = &hir.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    let ExprKind::Tuple { elements } = &hir.expr(init.expect("an initializer")).kind else {
        panic!("the initializer is a tuple");
    };
    let ExprKind::Match { arms, .. } = &hir.expr(elements[0]).kind else {
        panic!("the first element is the expanded match");
    };
    let Res::Local(arm_binding) = path_res(&hir, arms[0].body) else {
        panic!("the arm body references its binding");
    };
    let Res::Local(caller_binding) = path_res(&hir, elements[1]) else {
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
    let record = hir.expansions()[0];
    assert_eq!(record.kind, MacroKind::Expr);
    assert_ne!(
        record.ctx,
        seal_symbol::SyntaxContextId::ROOT,
        "template tokens carry the definition's context"
    );
    assert_eq!(hir.expansions_of(record.definition).count(), 1);
    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(hir.expr(tail(&hir, main)).kind, ExprKind::Lit(_)));
}

#[test]
fn an_unknown_macro_is_reported_and_lowers_to_an_error() {
    let fixture = Fixture::new("func main() -> i32 { missing!() }");
    let hir = fixture.lower();

    fixture.expect("E2220", "unknown macro `missing`");
    let (_, main) = function(&fixture, &hir, "main");
    assert!(matches!(hir.expr(tail(&hir, main)).kind, ExprKind::Error));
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
        hir.expr(tail(&hir, main)).kind,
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
        hir.expr(tail(&hir, main)).kind,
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
        hir.expr(tail(&hir, main)).kind,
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
        hir.expr(tail(&hir, main)).kind,
        ExprKind::Binary { .. }
    ));
}
