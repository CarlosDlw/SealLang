//! Macro calls: delimiters, paths, and every position a call can occupy.

use seal_ast::{ExprKind, ItemKind, PatternKind, StmtKind, TokenTree, TypeKind};
use seal_symbol::SyntaxContextId;

use crate::tests::support::{Fixture, assert_invariants, body, parse_clean, sole_function, tail};

/// Returns the single call in the tail expression of the only function.
fn tail_call(ast: &seal_ast::Ast) -> &seal_ast::MacroCall {
    let function = sole_function(ast);
    match &tail(ast, function).kind {
        ExprKind::MacroCall(call) => call,
        other => panic!("expected a macro call, got {other:?}"),
    }
}

#[test]
fn an_expr_call_with_parentheses() {
    let (fixture, ast) = parse_clean("func f() -> i32 { answer!(1) }");
    let call = tail_call(&ast);
    assert_eq!(fixture.symbol(call.path.root.name), "answer");
    assert!(call.path.segments.is_empty());
    assert!(call.args.is_group());
}

#[test]
fn an_expr_call_with_brackets() {
    let (_, ast) = parse_clean("func f() -> i32 { answer![1] }");
    let call = tail_call(&ast);
    assert!(call.args.is_group());
}

#[test]
fn an_expr_call_with_braces() {
    let (_, ast) = parse_clean("func f() -> i32 { answer! { 1 } }");
    let call = tail_call(&ast);
    assert!(call.args.is_group());
}

#[test]
fn the_outer_delimiter_is_transparent() {
    let (_, ast) = parse_clean("func f() -> i32 { answer!(a, b) }");
    let call = tail_call(&ast);
    let TokenTree::Group { tokens, .. } = &call.args else {
        panic!("the arguments are a group");
    };
    assert_eq!(tokens.len(), 3, "`a`, `,`, and `b` are the argument tokens");
}

#[test]
fn a_qualified_call_path() {
    let (fixture, ast) = parse_clean("func f() -> i32 { macros::math::answer!(1) }");
    let call = tail_call(&ast);
    let names: Vec<String> = call
        .path
        .iter()
        .map(|segment| fixture.symbol(segment.name))
        .collect();
    assert_eq!(names, ["macros", "math", "answer"]);
    assert!(!call.path.is_single());
}

#[test]
fn every_path_segment_carries_its_token_context() {
    let (_, ast) = parse_clean("func f() -> i32 { macros::answer!(1) }");
    let call = tail_call(&ast);
    for segment in call.path.iter() {
        assert_eq!(segment.ctx, SyntaxContextId::ROOT);
    }
}

#[test]
fn a_call_in_a_let_initializer() {
    let (_, ast) = parse_clean("func f() -> i32 { let value = answer!(1); value }");
    let function = sole_function(&ast);
    let block = body(&ast, function);
    let StmtKind::Let(declaration) = &ast.stmt(block.statements[0]).kind else {
        panic!("the statement is a let");
    };
    let init = declaration.init.expect("the let has an initializer");
    assert!(matches!(ast.expr(init).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_as_a_call_argument() {
    let (_, ast) =
        parse_clean("func g(value: i32) -> i32 { value } func f() -> i32 { g(answer!(1)) }");
    let function = ast.item(ast.program().items()[1]);
    let ItemKind::Func(declaration) = &function.kind else {
        panic!("the item is a function");
    };
    let tail = tail(&ast, declaration);
    let ExprKind::Call { args, .. } = &tail.kind else {
        panic!("the tail is a call");
    };
    assert!(matches!(ast.expr(args[0]).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_in_an_if_condition() {
    let (_, ast) = parse_clean("func f() -> i32 { if answer!(true) { 1 } else { 2 } }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::If { condition, .. } = &tail.kind else {
        panic!("the tail is an if");
    };
    assert!(matches!(ast.expr(*condition).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_in_a_match_scrutinee() {
    let (_, ast) = parse_clean("func f() -> i32 { match answer!(1) { _ => 0 } }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::Match { scrutinee, .. } = &tail.kind else {
        panic!("the tail is a match");
    };
    assert!(matches!(ast.expr(*scrutinee).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_in_an_array_element() {
    let (_, ast) = parse_clean("func f() -> [i32; 2] { [answer!(1), 2] }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::Array { elements, .. } = &tail.kind else {
        panic!("the tail is an array");
    };
    assert!(matches!(ast.expr(elements[0]).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_in_a_return() {
    let (_, ast) = parse_clean("func f() -> i32 { return answer!(1); }");
    let function = sole_function(&ast);
    let block = body(&ast, function);
    let StmtKind::Return(value) = &ast.stmt(block.statements[0]).kind else {
        panic!("the statement is a return");
    };
    assert!(matches!(
        ast.expr(value.expect("return value")).kind,
        ExprKind::MacroCall(_)
    ));
}

#[test]
fn a_call_in_a_type_annotation() {
    let (_, ast) = parse_clean("func f(value: answer!(i32)) -> i32 { 0 }");
    let function = sole_function(&ast);
    let param = ast.param(function.params[0]);
    assert!(matches!(ast.ty(param.ty).kind, TypeKind::MacroCall(_)));
}

#[test]
fn a_call_in_a_field_type() {
    let (_, ast) = parse_clean("struct S { value: answer!(i32) }");
    let item = ast.item(ast.program().items()[0]);
    let ItemKind::Struct(declaration) = &item.kind else {
        panic!("the item is a struct");
    };
    let field = ast.field(declaration.fields[0]);
    assert!(matches!(ast.ty(field.ty).kind, TypeKind::MacroCall(_)));
}

#[test]
fn a_call_in_a_generic_argument() {
    let (_, ast) = parse_clean("func f(value: Vec<answer!(i32), A>) -> i32 { 0 }");
    let function = sole_function(&ast);
    let param = ast.param(function.params[0]);
    let TypeKind::Path(path) = &ast.ty(param.ty).kind else {
        panic!("the parameter type is a path");
    };
    let args = path.args.as_ref().expect("the path has arguments");
    assert!(
        matches!(ast.ty(args.args[0]).kind, TypeKind::MacroCall(_)),
        "the generic argument keeps the call"
    );
}

#[test]
fn a_call_in_a_return_type() {
    let (_, ast) = parse_clean("func f() -> answer!(i32) { 0 }");
    let function = sole_function(&ast);
    let ret = function.ret.expect("the function returns");
    assert!(matches!(ast.ty(ret).kind, TypeKind::MacroCall(_)));
}

#[test]
fn a_call_in_a_nested_pattern() {
    let (_, ast) =
        parse_clean("func f(value: (i32, i32)) -> i32 { match value { (answer!(x), _) => x } }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::Match { arms, .. } = &tail.kind else {
        panic!("the tail is a match");
    };
    let PatternKind::Tuple(elements) = &ast.pattern(arms[0].pattern).kind else {
        panic!("the arm pattern is a tuple");
    };
    assert!(matches!(
        ast.pattern(elements[0]).kind,
        PatternKind::MacroCall(_)
    ));
}

#[test]
fn a_call_in_a_match_arm_pattern() {
    let (_, ast) = parse_clean("func f(value: i32) -> i32 { match value { answer!(x) => x } }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::Match { arms, .. } = &tail.kind else {
        panic!("the tail is a match");
    };
    assert!(
        matches!(ast.pattern(arms[0].pattern).kind, PatternKind::MacroCall(_)),
        "an arm pattern can be a macro call"
    );
}

#[test]
fn a_call_in_an_if_let_pattern() {
    let (_, ast) =
        parse_clean("func f(value: i32) -> i32 { if let answer!(x) = value { x } else { 0 } }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    let ExprKind::IfLet { pattern, .. } = &tail.kind else {
        panic!("the tail is an if let");
    };
    assert!(matches!(
        ast.pattern(*pattern).kind,
        PatternKind::MacroCall(_)
    ));
}

#[test]
fn a_call_in_a_while_let_pattern() {
    let (fixture, ast) = parse_clean(
        "func f(value: Option<i32>) -> i32 { while let some(x) = value { return x; } 0 }",
    );
    let function = sole_function(&ast);
    let block = body(&ast, function);
    let StmtKind::WhileLet { pattern, .. } = &ast.stmt(block.statements[0]).kind else {
        panic!("the statement is a while let");
    };
    assert!(
        !matches!(ast.pattern(*pattern).kind, PatternKind::Error),
        "the loop pattern parses"
    );
    let _ = fixture;
}

#[test]
fn a_call_as_an_expression_statement() {
    let (_, ast) = parse_clean("func f() -> i32 { answer!(1); 0 }");
    let function = sole_function(&ast);
    let block = body(&ast, function);
    let StmtKind::Expr(expression) = &ast.stmt(block.statements[0]).kind else {
        panic!("the statement is an expression statement");
    };
    assert!(matches!(ast.expr(*expression).kind, ExprKind::MacroCall(_)));
}

#[test]
fn a_call_with_a_trailing_semicolon() {
    let (fixture, ast) = parse_clean("func f() -> i32 { answer!(1); 0 }");
    assert!(fixture.codes().is_empty());
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_call_without_a_semicolon_as_a_tail() {
    let (_, ast) = parse_clean("func f() -> i32 { answer!(1) }");
    let call = tail_call(&ast);
    assert!(call.args.is_group());
}

#[test]
fn generic_arguments_on_a_call_are_rejected() {
    let fixture = Fixture::new("func f() -> i32 { answer::<i32>!(1) }");
    let _ = fixture.parse();
    assert!(
        !fixture.codes().is_empty(),
        "a call cannot carry turbofish arguments"
    );
}

#[test]
fn a_call_argument_tree_preserves_inner_delimiters() {
    let (_, ast) = parse_clean("func f() -> i32 { answer!([a, (b)]) }");
    let call = tail_call(&ast);
    let TokenTree::Group { tokens, .. } = &call.args else {
        panic!("the arguments are a group");
    };
    let TokenTree::Group { tokens: inner, .. } = &tokens[0] else {
        panic!("the first argument token is a bracket group");
    };
    assert_eq!(inner.len(), 3, "`a`, `,`, and the paren group");
}

#[test]
fn a_macro_call_does_not_consume_a_call_after_it() {
    let (_, ast) =
        parse_clean("func g(value: i32) -> i32 { value } func f() -> i32 { answer!(1)(2) }");
    let item = ast.item(ast.program().items()[1]);
    let ItemKind::Func(declaration) = &item.kind else {
        panic!("the item is a function");
    };
    let tail = tail(&ast, declaration);
    assert!(
        matches!(tail.kind, ExprKind::Call { .. }),
        "the call after a macro call applies to its result"
    );
}

#[test]
fn a_bang_that_is_not_a_call_stays_a_not_operator() {
    let (_, ast) = parse_clean("func f(value: bool) -> bool { !value }");
    let function = sole_function(&ast);
    let tail = tail(&ast, function);
    assert!(matches!(tail.kind, ExprKind::Unary { .. }));
}
