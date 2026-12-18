//! Parsing of `&pattern` and `&mut pattern`.

use seal_ast::{ExprKind, PatternKind};

use super::support::{assert_invariants, body, function, parse_clean};

fn match_pattern(source: &str) -> (seal_ast::Ast, seal_ast::PatternId) {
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
    (ast, pattern)
}

#[test]
fn shared_and_exclusive_reference_patterns_wrap_the_inner_pattern() {
    let (ast, pattern) =
        match_pattern("func f(value: *mut i32) -> i32 { match value { &mut x => x } }");
    let PatternKind::Reference { mutable, pattern } = &ast.pattern(pattern).kind else {
        panic!("expected a reference pattern");
    };
    assert!(*mutable);
    assert!(matches!(
        &ast.pattern(*pattern).kind,
        PatternKind::Path { .. }
    ));

    let (ast, pattern) =
        match_pattern("func f(value: *i32) -> i32 { match value { &0 => 1, _ => 0 } }");
    let PatternKind::Reference {
        mutable: false,
        pattern,
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected a shared reference pattern");
    };
    assert!(matches!(
        &ast.pattern(*pattern).kind,
        PatternKind::Literal(_)
    ));
}

#[test]
fn double_ampersand_nests_two_reference_patterns() {
    let (ast, pattern) =
        match_pattern("func f(value: **i32) -> i32 { match value { &&x => **x } }");
    let PatternKind::Reference {
        mutable: false,
        pattern: inner,
    } = &ast.pattern(pattern).kind
    else {
        panic!("expected an outer reference pattern");
    };
    let PatternKind::Reference {
        mutable: false,
        pattern: binding,
    } = &ast.pattern(*inner).kind
    else {
        panic!("expected an inner reference pattern");
    };
    assert!(matches!(
        &ast.pattern(*binding).kind,
        PatternKind::Path { .. }
    ));
}

#[test]
fn ampersand_binds_tighter_than_pipe() {
    let (ast, pattern) =
        match_pattern("func f(value: *i32) -> i32 { match value { &1 | &2 => 0, _ => 1 } }");
    let PatternKind::Or(alternatives) = &ast.pattern(pattern).kind else {
        panic!("`&` must bind tighter than `|`");
    };
    assert_eq!(alternatives.len(), 2);
    for alternative in alternatives {
        assert!(matches!(
            &ast.pattern(*alternative).kind,
            PatternKind::Reference { .. }
        ));
    }

    let (ast, pattern) =
        match_pattern("func f(value: *i32) -> i32 { match value { &(1 | 2) => 0, _ => 1 } }");
    let PatternKind::Reference { pattern, .. } = &ast.pattern(pattern).kind else {
        panic!("expected a reference pattern around the alternatives");
    };
    assert!(matches!(
        &ast.pattern(*pattern).kind,
        PatternKind::Or(alternatives) if alternatives.len() == 2
    ));
}
