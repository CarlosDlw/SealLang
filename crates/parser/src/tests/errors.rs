//! Diagnostic codes and targeted recovery.

use seal_ast::{ExprKind, ItemKind, StmtKind};
use seal_diagnostics::LabelStyle;

use crate::tests::support::{Fixture, body, sole_function};

#[test]
fn recovery_keeps_the_function_after_a_broken_one() {
    let fixture = Fixture::new("func broken( { let x = ; } func good() -> i32 { 1 }");
    let ast = fixture.parse();
    let codes = fixture.codes();
    assert!(
        codes.iter().any(|code| code == "E1002" || code == "E1003"),
        "expected syntax errors, got {codes:?}"
    );
    assert_eq!(ast.program().len(), 2);
    assert!(matches!(
        ast.item(ast.program().items()[1]).kind,
        ItemKind::Func(_)
    ));
}

#[test]
fn top_level_garbage_is_skipped_until_the_next_function() {
    let fixture = Fixture::new("let x = 1; @ nope; func main() {}");
    let ast = fixture.parse();
    fixture.expect("E1001", "expected an item");
    assert_eq!(ast.program().len(), 2);
    assert!(matches!(
        ast.item(ast.program().items()[1]).kind,
        ItemKind::Func(_)
    ));
}

#[test]
fn a_bad_expression_does_not_lose_following_statements() {
    let fixture = Fixture::new("func main() { let x = ; let y = 2; y }");
    let ast = fixture.parse();
    fixture.expect("E1003", "expected an expression");
    let declaration = crate::tests::support::sole_function(&ast);
    let block = crate::tests::support::body(&ast, declaration);
    assert_eq!(block.statements.len(), 2);
    assert!(block.tail.is_some());
}

#[test]
fn unexpected_keywords_in_expression_position_are_diagnosed() {
    let fixture = Fixture::new("func main() { func }");
    let _ = fixture.parse();
    fixture.expect("E1003", "expected an expression");
}

#[test]
fn a_trailing_token_after_a_function_is_diagnosed() {
    let fixture = Fixture::new("func main() {} strange");
    let ast = fixture.parse();
    fixture.expect("E1001", "expected an item");
    assert_eq!(ast.program().len(), 2);
}

#[test]
fn every_parser_error_has_a_stable_code() {
    let cases = [
        ("let x = 1;", "E1001"),
        ("func f()", "E1002"),
        ("func main() { ; }", "E1003"),
        ("func f(a:) {}", "E1004"),
        ("func () {}", "E1005"),
        ("func main() { 1 = 2 }", "E1006"),
        ("func main() { let x; }", "E1007"),
    ];
    for (source, expected) in cases {
        let fixture = Fixture::new(source);
        let _ = fixture.parse();
        assert!(
            fixture.codes().iter().any(|code| code == expected),
            "source {source:?} did not produce {expected}: {:?}",
            fixture.codes()
        );
    }
}

#[test]
fn deeply_nested_parentheses_hit_the_nesting_limit() {
    let source = format!("func main() {{ {}1{} }}", "(".repeat(400), ")".repeat(400));
    let fixture = Fixture::new(&source);
    let _ = fixture.parse();
    fixture.expect("E1008", "nested too deeply");
}

#[test]
fn deeply_nested_pointer_types_hit_the_nesting_limit() {
    let source = format!("func f(p: {}i32) {{}}", "*".repeat(400));
    let fixture = Fixture::new(&source);
    let _ = fixture.parse();
    fixture.expect("E1008", "nested too deeply");
}

#[test]
fn diagnostics_are_not_duplicated_for_one_mistake() {
    let fixture = Fixture::new("func main() { let x = ; }");
    let _ = fixture.parse();
    let e1003 = fixture
        .codes()
        .iter()
        .filter(|code| code.as_str() == "E1003")
        .count();
    assert_eq!(e1003, 1);
}

#[test]
fn question_without_an_operand_is_diagnosed_as_postfix() {
    for source in ["func main() { ? }", "func main() { 1 + ?2 }"] {
        let fixture = Fixture::new(source);
        let _ = fixture.parse();
        fixture.expect("E1003", "`?` is a postfix operator");
    }
}

#[test]
fn question_in_a_pattern_is_diagnosed() {
    let fixture = Fixture::new("func main() { match 1 { ? => 0 } }");
    let _ = fixture.parse();
    fixture.expect("E1011", "`?` is an expression operator, not a pattern");
}

#[test]
fn question_after_a_binding_pattern_is_diagnosed() {
    let fixture = Fixture::new("func main() { match 1 { Some(x?) => 0 } }");
    let _ = fixture.parse();
    fixture.expect(
        "E1011",
        "`?` is an expression operator, not a pattern suffix",
    );
}

#[test]
fn question_in_a_type_is_diagnosed() {
    let fixture = Fixture::new("func f(value: ?Sized) {}");
    let _ = fixture.parse();
    fixture.expect("E1004", "`?` is not a type");
}

#[test]
fn a_call_missing_its_closing_parenthesis_ends_where_it_was_omitted() {
    let source = "func f() { g(1\n let y = 2; }";
    let fixture = Fixture::new(source);
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `)` to close the call");
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    assert_eq!(block.statements.len(), 2, "the following `let` survives");
    let StmtKind::Expr(expr) = ast.stmt(block.statements[0]).kind else {
        panic!("expected an expression statement");
    };
    let span = ast.expr(expr).span;
    let call_start = source.find("g(").expect("source has the call") as u32;
    let let_start = source.find("let").expect("source has the next statement") as u32;
    assert_eq!(span.lo().to_u32(), call_start);
    assert_eq!(span.hi().to_u32(), let_start);
    assert!(matches!(
        ast.stmt(block.statements[1]).kind,
        StmtKind::Let(_)
    ));
}

#[test]
fn a_call_cut_off_at_end_of_input_has_a_zero_width_span_at_the_end() {
    let source = "func f() { g(";
    let fixture = Fixture::new(source);
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `)` to close the call");
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    let expr = block.tail.expect("the truncated call is the block tail");
    let span = ast.expr(expr).span;
    assert_eq!(span.hi().to_u32(), source.len() as u32);
    let diagnostic = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.message().contains("close the call"))
        .expect("the missing `)` is reported");
    let primary = diagnostic
        .labels()
        .iter()
        .find(|label| label.style == LabelStyle::Primary)
        .expect("the missing `)` label is attached");
    assert!(primary.span.is_empty());
    assert_eq!(primary.span.lo().to_u32(), source.len() as u32);
}

#[test]
fn a_malformed_argument_keeps_the_next_argument_and_statement() {
    let source = "func f() { g(1 +, 2); let y = 3; }";
    let fixture = Fixture::new(source);
    let ast = fixture.parse();
    fixture.expect("E1003", "expected an expression");
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    assert_eq!(block.statements.len(), 2);
    let StmtKind::Expr(expr) = ast.stmt(block.statements[0]).kind else {
        panic!("expected an expression statement");
    };
    let ExprKind::Call { args, .. } = &ast.expr(expr).kind else {
        panic!("expected a call expression");
    };
    assert_eq!(args.len(), 2, "the comma and the second argument survive");
    assert!(matches!(
        ast.stmt(block.statements[1]).kind,
        StmtKind::Let(_)
    ));
}

#[test]
fn statement_recovery_keeps_nested_delimiters_together() {
    let source = "func f() { ) (let x = 1); let y = 2; }";
    let fixture = Fixture::new(source);
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `;` after this expression");
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    assert_eq!(
        block.statements.len(),
        2,
        "recovery skips the parenthesized fragment instead of parsing inside it"
    );
    let StmtKind::Expr(first) = ast.stmt(block.statements[0]).kind else {
        panic!("expected the error expression statement");
    };
    assert!(matches!(ast.expr(first).kind, ExprKind::Error));
    let StmtKind::Let(binding) = &ast.stmt(block.statements[1]).kind else {
        panic!("expected the `let y` statement after recovery");
    };
    assert_eq!(
        fixture.symbol(
            ast.simple_binding(binding.pattern)
                .expect("the recovered binding is a simple name")
                .name
        ),
        "y"
    );
}
