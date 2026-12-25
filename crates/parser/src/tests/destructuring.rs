//! Pattern-based binding syntax: `let`, `let ... else`, parameters, and
//! closure parameters.

use seal_ast::{Ast, ExprKind, ItemKind, PatternKind, StmtKind};

use super::support::{Fixture, assert_invariants, body, parse_clean, sole_function};

fn first_let_pattern<'a>(ast: &'a Ast, declaration: &seal_ast::FnDecl) -> &'a PatternKind {
    let block = body(ast, declaration);
    let StmtKind::Let(binding) = &ast.stmt(block.statements[0]).kind else {
        panic!("expected a let statement");
    };
    &ast.pattern(binding.pattern).kind
}

#[test]
fn let_accepts_every_pattern_shape() {
    let cases = [
        "Point { x, y: (a, b), .. }",
        "Option::Some(value)",
        "(first, (), [a, b], &c, &mut d)",
        "[first, .., last]",
        "_",
        "binding @ Point { x: 1, .. }",
        "0 | 1 | 2",
        "ref borrowed",
        "ref mut exclusive",
        "mut changing",
    ];
    for pattern in cases {
        let source = format!("func main() {{ let {pattern} = value; }}");
        let (fixture, ast) = parse_clean(&source);
        assert_invariants(&fixture, &ast);
        let declaration = sole_function(&ast);
        let _ = first_let_pattern(&ast, declaration);
    }

    let (_, ast) = parse_clean("func main() { let Point { x, y: (a, b), .. } = value; }");
    assert!(matches!(
        first_let_pattern(&ast, sole_function(&ast)),
        PatternKind::Struct { has_rest: true, .. }
    ));
    let (_, ast) = parse_clean("func main() { let (first, (), [a, b], &c, &mut d) = value; }");
    assert!(matches!(
        first_let_pattern(&ast, sole_function(&ast)),
        PatternKind::Tuple(items) if items.len() == 5
    ));
    let (_, ast) = parse_clean("func main() { let 0 | 1 | 2 = value; }");
    assert!(matches!(
        first_let_pattern(&ast, sole_function(&ast)),
        PatternKind::Or(alternatives) if alternatives.len() == 3
    ));
}

#[test]
fn let_accepts_aliases_generics_and_custom_dst_shaped_types() {
    for source in [
        "func main() { let value: Alias = value; }",
        "func main() { let Pair { first, second }: Pair<i32, bool> = pair; }",
        "func main() { let Wrapper { head, tail }: Wrapper<[u8]> = wrapper; }",
        "impl Type { func take(self: *mut Self) { let Type { field } = *self; } }",
    ] {
        let (fixture, ast) = parse_clean(source);
        assert_invariants(&fixture, &ast);
    }
}

#[test]
fn let_else_parses_and_records_the_failure_block() {
    let (fixture, ast) = parse_clean(
        "func main() { let Some(item): Option<i32> = option else { log(item); return; }; }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    let StmtKind::Let(binding) = &ast.stmt(block.statements[0]).kind else {
        panic!("expected a let statement");
    };
    let pattern_span = ast.pattern(binding.pattern).span;
    assert_eq!(fixture.text(pattern_span), "Some(item)");
    assert!(binding.ty.is_some());
    assert!(binding.init.is_some());
    let else_block = binding.else_block.expect("the else block is recorded");
    assert_eq!(
        fixture.text(ast.block(else_block).span),
        "{ log(item); return; }"
    );
    assert_eq!(
        fixture.text(ast.stmt(block.statements[0]).span),
        "let Some(item): Option<i32> = option else { log(item); return; };"
    );
}

#[test]
fn let_else_works_inside_nested_blocks_and_closures() {
    for source in [
        "func main() { if ready { let Some(value) = option else { return; }; } }",
        "func main() { let closure = || { let Some(value) = option else { return 0; }; value }; }",
        "func main() { for item in items { let Some(value) = item else { continue; }; } }",
    ] {
        let (fixture, ast) = parse_clean(source);
        assert_invariants(&fixture, &ast);
    }
}

#[test]
fn let_else_requires_an_initializer() {
    let fixture = Fixture::new("func main() { let Some(value) else { return; }; }");
    let ast = fixture.parse();
    fixture.expect("E1022", "requires an initializer");
    assert_invariants(&fixture, &ast);
}

#[test]
fn let_else_requires_a_braced_block() {
    let fixture = Fixture::new("func main() { let Some(value) = option else return; }");
    let ast = fixture.parse();
    fixture.expect("E1002", "after `let ... else`");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_missing_let_pattern_keeps_the_initializer_and_else_block() {
    let fixture = Fixture::new("func main() { let = value else { return; }; }");
    let ast = fixture.parse();
    fixture.expect("E1011", "expected a pattern");
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    let StmtKind::Let(binding) = &ast.stmt(block.statements[0]).kind else {
        panic!("expected a let statement");
    };
    assert!(binding.init.is_some(), "the initializer is kept");
    assert!(binding.else_block.is_some(), "the else block is kept");
}

#[test]
fn let_else_requires_a_semicolon() {
    let fixture = Fixture::new("func main() { let Some(value) = option else { return; } }");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `;` after the `let` binding");
    assert_invariants(&fixture, &ast);
}

#[test]
fn let_without_type_or_initializer_keeps_e1007() {
    let fixture = Fixture::new("func main() { let Point { x, y }; }");
    let ast = fixture.parse();
    fixture.expect("E1007", "needs a type or an initializer");
    assert_invariants(&fixture, &ast);
}

#[test]
fn let_without_initializer_accepts_simple_and_structural_shapes_syntactically() {
    let (fixture, ast) = parse_clean(
        "func main() { \
            let plain: i32; \
            let mut changed: i32; \
            let (first, second): (i32, i32); \
            let Point { x }: Point; \
        }",
    );
    assert_invariants(&fixture, &ast);
    let block = body(&ast, sole_function(&ast));
    assert_eq!(block.statements.len(), 4);
    for statement in &block.statements {
        let StmtKind::Let(binding) = &ast.stmt(*statement).kind else {
            panic!("expected a let statement");
        };
        assert!(binding.init.is_none());
        assert!(binding.ty.is_some());
    }
}

#[test]
fn function_and_method_parameters_accept_patterns() {
    let (fixture, ast) = parse_clean(
        "struct Point { x: i32, y: i32 } \
         trait Shape { func area(self: *Self) -> i32; func take(Point { x, y }: Point) -> i32 { x + y } } \
         impl Point { \
             func sum((a, b): (i32, i32), mut out: i32, _: i32) -> i32 { a + b + out } \
             func get(self: *Point) -> i32 { (*self).x } \
         } \
         func free(Point { x, .. }: Point) -> i32 { x }",
    );
    assert_invariants(&fixture, &ast);

    let ItemKind::Func(function) = &ast.item(ast.program().items()[3]).kind else {
        panic!("expected the free function");
    };
    assert!(matches!(
        ast.pattern(ast.param(function.params[0]).pattern).kind,
        PatternKind::Struct { .. }
    ));

    let ItemKind::Impl(implementation) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected the impl block");
    };
    let ItemKind::Func(sum) = &ast.item(implementation.functions[0]).kind else {
        panic!("expected the method");
    };
    assert!(matches!(
        ast.pattern(ast.param(sum.params[0]).pattern).kind,
        PatternKind::Tuple(_)
    ));
    assert!(matches!(
        ast.pattern(ast.param(sum.params[1]).pattern).kind,
        PatternKind::Binding { mutable: true, .. }
    ));
    assert!(matches!(
        ast.pattern(ast.param(sum.params[2]).pattern).kind,
        PatternKind::Wildcard
    ));

    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected the trait");
    };
    let ItemKind::TraitMethod(take) = &ast.item(declaration.methods[1]).kind else {
        panic!("expected the default trait method");
    };
    assert!(matches!(
        ast.pattern(ast.param(take.params[0]).pattern).kind,
        PatternKind::Struct { .. }
    ));
}

#[test]
fn bodyless_declarations_reject_structural_patterns() {
    let fixture = Fixture::new("trait Shape { func take((x, y): (i32, i32)); }");
    let ast = fixture.parse();
    fixture.expect("E1021", "parameter pattern needs a function body");
    assert_invariants(&fixture, &ast);

    let fixture = Fixture::new("trait Shape { func take(Point { x }: Point); }");
    let ast = fixture.parse();
    fixture.expect("E1021", "parameter pattern needs a function body");
    assert_invariants(&fixture, &ast);

    let (fixture, ast) =
        parse_clean("trait Shape { func area(self: *Self) -> i32; func skip(_: i32); }");
    assert_invariants(&fixture, &ast);
}

#[test]
fn receiver_shorthand_still_constructs_a_self_binding_pattern() {
    let (fixture, ast) = parse_clean(
        "struct Cursor { pos: i32 } \
         impl Cursor { func get(self: *Cursor) -> i32 { (*self).pos } }",
    );
    assert_invariants(&fixture, &ast);
    let ItemKind::Impl(implementation) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected the impl block");
    };
    let ItemKind::Func(get) = &ast.item(implementation.functions[0]).kind else {
        panic!("expected the method");
    };
    let param = ast.param(get.params[0]);
    let binding = ast
        .param_binding(get.params[0])
        .expect("receiver shorthand is a simple binding");
    assert_eq!(fixture.symbol(binding.name), "self");
    assert_eq!(fixture.text(binding.name_span), "self");
    assert_eq!(fixture.text(param.span), "self: *Cursor");
}

#[test]
fn extern_parameters_keep_the_identifier_type_grammar() {
    let fixture = Fixture::new("extern \"c\" { func f((a, b): T); }");
    let _ = fixture.parse();
    fixture.expect("E1005", "a parameter name");
}

#[test]
fn closure_parameters_accept_patterns_and_types() {
    let (fixture, ast) = parse_clean(
        "func main() -> i32 { \
            |Point { x, y }: Point, (a, b), _| x + y + a + b \
        }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let (_, params, _, _) = tail_closure(&ast, declaration);
    assert_eq!(params.len(), 3);
    assert!(matches!(
        ast.pattern(params[0].pattern).kind,
        PatternKind::Struct { .. }
    ));
    assert!(params[0].ty.is_some());
    assert!(matches!(
        ast.pattern(params[1].pattern).kind,
        PatternKind::Tuple(_)
    ));
    assert!(params[1].ty.is_none());
    assert!(matches!(
        ast.pattern(params[2].pattern).kind,
        PatternKind::Wildcard
    ));
}

#[test]
fn closure_parameter_parenthesized_or_pattern_is_accepted() {
    let (fixture, ast) = parse_clean("func main() -> i32 { |(A | B)| 0 }");
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let (_, params, _, _) = tail_closure(&ast, declaration);
    assert_eq!(params.len(), 1);
    assert!(matches!(
        &ast.pattern(params[0].pattern).kind,
        PatternKind::Or(alternatives) if alternatives.len() == 2
    ));
}

#[test]
fn closure_parameter_unparenthesized_or_pattern_is_e1023() {
    let fixture = Fixture::new("func main() -> i32 { |A | B| 0 }");
    let ast = fixture.parse();
    fixture.expect("E1023", "parenthesize an or-pattern");
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let block = body(&ast, declaration);
    let ExprKind::Closure { params, .. } = &ast.expr(block.tail.expect("tail closure")).kind else {
        panic!("expected a closure tail");
    };
    assert_eq!(params.len(), 1);
    assert!(matches!(
        &ast.pattern(params[0].pattern).kind,
        PatternKind::Or(alternatives) if alternatives.len() == 2
    ));
}

#[test]
fn closure_body_bit_or_after_parameter_keeps_its_meaning() {
    let (fixture, ast) = parse_clean("func main() -> i32 { |x| x | 1 }");
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let (_, params, _, body_expr) = tail_closure(&ast, declaration);
    assert_eq!(params.len(), 1);
    assert!(matches!(
        ast.expr(body_expr).kind,
        ExprKind::Binary {
            op: seal_ast::BinaryOp::BitOr,
            ..
        }
    ));
}

fn tail_closure<'a>(
    ast: &'a Ast,
    declaration: &'a seal_ast::FnDecl,
) -> (
    bool,
    &'a [seal_ast::ClosureParam],
    Option<seal_ast::TypeId>,
    seal_ast::ExprId,
) {
    let block = body(ast, declaration);
    let ExprKind::Closure {
        is_move,
        params,
        ret,
        body: closure_body,
    } = &ast
        .expr(block.tail.expect("the fixture has a tail closure"))
        .kind
    else {
        panic!("expected a closure tail");
    };
    (*is_move, params, *ret, *closure_body)
}
