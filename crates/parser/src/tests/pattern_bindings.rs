//! Parsing of binding modifiers and reference patterns.

use seal_ast::{BindingRef, ExprKind, PatternKind};

use super::support::{Fixture, assert_invariants, body, function, parse_clean};

fn match_pattern(source: &str) -> (Fixture, seal_ast::Ast, seal_ast::PatternId) {
    let (fixture, ast) = parse_clean(source);
    assert_invariants(&fixture, &ast);
    let declaration = function(&ast, ast.program().items().len() - 1);
    let tail = body(&ast, declaration)
        .tail
        .expect("the function has a tail expression");
    let ExprKind::Match { arms, .. } = &ast.expr(tail).kind else {
        panic!("expected a match expression");
    };
    let pattern = arms[0].pattern;
    (fixture, ast, pattern)
}

#[test]
fn mut_ref_and_ref_mut_bindings_record_their_modifiers() {
    let (fixture, ast, pattern) =
        match_pattern("func f(value: i32) -> i32 { match value { mut x => { x = 1; x } } }");
    let PatternKind::Binding {
        name,
        mutable,
        by_ref,
        ..
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "x");
    assert!(*mutable);
    assert_eq!(*by_ref, None);

    let (fixture, ast, pattern) =
        match_pattern("func f(value: i32) -> i32 { match value { ref x => *x } }");
    let PatternKind::Binding {
        name,
        mutable,
        by_ref,
        ..
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "x");
    assert!(!*mutable);
    assert_eq!(*by_ref, Some(BindingRef::Shared));

    let (fixture, ast, pattern) =
        match_pattern("func f(value: i32) -> i32 { match value { ref mut x => *x } }");
    let PatternKind::Binding {
        name,
        mutable,
        by_ref,
        ..
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "x");
    assert!(!*mutable);
    assert_eq!(*by_ref, Some(BindingRef::Exclusive));
}

#[test]
fn modifiers_combine_with_at_subpatterns_and_shorthand_fields() {
    let (_, ast, pattern) = match_pattern(
        "struct Point { x: i32, y: i32 } \
         func f(point: Point) -> i32 { match point { value @ 1..=9 => value, _ => 0 } }",
    );
    assert!(matches!(
        &ast.pattern(pattern).kind,
        PatternKind::Binding {
            pattern: Some(_),
            ..
        }
    ));

    let (fixture, ast, pattern) = match_pattern(
        "struct Point { x: i32, y: i32 } \
         func f(point: Point) -> i32 { \
           match point { \
             Point { mut x, ref y } => { x = 1; *y },\
           } \
         }",
    );
    let PatternKind::Struct { fields, .. } = &ast.pattern(pattern).kind else {
        panic!("expected a struct pattern");
    };
    let PatternKind::Binding {
        name,
        mutable,
        by_ref,
        pattern,
        ..
    } = &ast.pattern(fields[0].pattern).kind
    else {
        panic!("expected a shorthand binding");
    };
    assert_eq!(fixture.symbol(*name), "x");
    assert!(*mutable);
    assert_eq!(*by_ref, None);
    assert!(pattern.is_none());

    let PatternKind::Binding {
        name,
        mutable,
        by_ref,
        ..
    } = &ast.pattern(fields[1].pattern).kind
    else {
        panic!("expected a shorthand binding");
    };
    assert_eq!(fixture.symbol(*name), "y");
    assert!(!*mutable);
    assert_eq!(*by_ref, Some(BindingRef::Shared));

    let (fixture, ast, pattern) =
        match_pattern("func f(value: i32) -> i32 { match value { mut n @ 1..=9 => n, _ => 0 } }");
    let PatternKind::Binding {
        name,
        mutable,
        pattern: Some(_),
        ..
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected a modified `@` binding");
    };
    assert_eq!(fixture.symbol(*name), "n");
    assert!(*mutable);
}

#[test]
fn contextual_ref_remains_a_plain_binding_name() {
    let (fixture, ast, pattern) =
        match_pattern("func f(value: i32) -> i32 { match value { ref => 0 } }");
    let PatternKind::Path { name, .. } = &ast.pattern(pattern).kind else {
        panic!("expected a path pattern for the bare name `ref`");
    };
    assert_eq!(fixture.symbol(*name), "ref");
}

#[test]
fn invalid_binding_modifier_combinations_report_e2125() {
    for source in [
        "func f(value: i32) -> i32 { match value { mut ref x => x } }",
        "func f(value: i32) -> i32 { match value { mut mut x => x } }",
        "func f(value: i32) -> i32 { match value { ref mut mut x => *x } }",
        "func f(value: i32) -> i32 { match value { mut _ => 0 } }",
    ] {
        let fixture = Fixture::new(source);
        let ast = fixture.parse();
        assert_invariants(&fixture, &ast);
        fixture.expect("E2125", "binding modifier");
    }

    let fixture = Fixture::new(
        "struct Point { x: i32 } \
         func f(point: Point) -> i32 { match point { Point { mut x: 0 } => 0, _ => 1 } }",
    );
    let ast = fixture.parse();
    assert_invariants(&fixture, &ast);
    fixture.expect("E2125", "shorthand");
}
