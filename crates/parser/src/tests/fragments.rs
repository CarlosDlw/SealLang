//! Fragment parsing, stop sets, template validation, and sigil rejection.

use seal_ast::{CaptureKind, MacroKind};
use seal_lexer::{Token, TokenKind};

use super::support::{Fixture, assert_fragment_invariants, assert_invariants};
use crate::{
    Fragment, FragmentError, FragmentKind, FragmentRoot, StopSet, TemplateError, TemplateHole,
    parse_fragment, try_parse_fragment, validate_template,
};

/// Probes a fragment with a stop set.
fn probe(
    source: &str,
    kind: FragmentKind,
    stops: &[TokenKind],
) -> (Fixture, Result<Fragment, FragmentError>) {
    let fixture = Fixture::new(source);
    let tokens = fixture.tokens();
    let result = try_parse_fragment(
        kind,
        &tokens,
        StopSet::from_tokens(stops.iter().copied()),
        &fixture.interner,
    );
    (fixture, result)
}

/// Parses a fragment and fails the test on a syntax error.
fn fragment(source: &str, kind: FragmentKind) -> Fragment {
    fragment_with_fixture(source, kind).1
}

/// Parses a fragment and keeps the fixture whose interner names its symbols.
fn fragment_with_fixture(source: &str, kind: FragmentKind) -> (Fixture, Fragment) {
    let (fixture, result) = probe(source, kind, &[]);
    fixture.assert_clean();
    match result {
        Ok(fragment) => {
            assert_fragment_invariants(&fragment);
            (fixture, fragment)
        }
        Err(error) => panic!("fragment was rejected: {:?}", error.message),
    }
}

/// Returns the number of tokens the fragment consumed.
fn consumed(source: &str, kind: FragmentKind, stops: &[TokenKind]) -> usize {
    let (fixture, result) = probe(source, kind, stops);
    fixture.assert_clean();
    result.expect("the fragment parses").consumed
}

/// Replaces placeholder identifiers with hole markers and validates a template.
fn validate(
    source: &str,
    kind: MacroKind,
    holes: &[(&str, CaptureKind)],
) -> (
    Fixture,
    Vec<Token>,
    Vec<TemplateHole>,
    Result<(), TemplateError>,
) {
    let fixture = Fixture::new(source);
    let tokens = fixture.tokens();
    fixture.assert_clean();
    let mut table = Vec::new();
    for (placeholder, capture) in holes {
        let marker = fixture.interner.intern(&format!("\u{e000}{placeholder}"));
        let span = tokens
            .iter()
            .find(|token| token.kind == TokenKind::Ident(fixture.interner.intern(placeholder)))
            .map_or_else(Default::default, |token| token.span);
        table.push(TemplateHole {
            marker,
            kind: *capture,
            span,
        });
    }
    let replaced: Vec<Token> = tokens
        .iter()
        .map(|token| {
            if let TokenKind::Ident(symbol) = token.kind {
                let text = fixture.interner.resolve(symbol);
                if let Some(hole) = holes
                    .iter()
                    .position(|(placeholder, _)| *placeholder == text)
                {
                    return Token::new(
                        TokenKind::Ident(table[hole].marker),
                        token.span,
                        token.preceded_by_newline,
                    );
                }
            }
            *token
        })
        .collect();
    let result = validate_template(kind, &replaced, &table, &fixture.interner);
    (fixture, replaced, table, result)
}

fn code(error: &TemplateError) -> &'static str {
    error.code_str()
}

#[test]
fn a_dollar_outside_a_rule_is_e1018() {
    let fixture = Fixture::new("func f() { $ }");
    fixture.parse();
    fixture.expect("E1018", "macro rule");
}

#[test]
fn a_hash_outside_a_template_is_e1019() {
    let fixture = Fixture::new("func f() { # }");
    fixture.parse();
    fixture.expect("E1019", "macro template");
}

#[test]
fn a_backtick_outside_a_template_is_e1020() {
    let fixture = Fixture::new("func f() { `name` }");
    fixture.parse();
    fixture.expect("E1020", "identifier template");
}

#[test]
fn a_hash_in_a_matcher_is_e1019() {
    let fixture = Fixture::new("func f() { let #x = 1; }");
    fixture.parse();
    fixture.expect("E1019", "template");
}

#[test]
fn a_backtick_in_a_matcher_is_e1020() {
    let fixture = Fixture::new("func f() { let `x` = 1; }");
    fixture.parse();
    fixture.expect("E1020", "template");
}

#[test]
fn expr_fragment_stops_at_comma() {
    assert_eq!(
        consumed(
            "a , b",
            FragmentKind::Capture(CaptureKind::Expr),
            &[TokenKind::Comma]
        ),
        1
    );
}

#[test]
fn expr_fragment_stops_at_fat_arrow() {
    assert_eq!(
        consumed(
            "a => b",
            FragmentKind::Capture(CaptureKind::Expr),
            &[TokenKind::FatArrow]
        ),
        1
    );
}

#[test]
fn expr_fragment_does_not_stop_inside_parens() {
    assert_eq!(
        consumed(
            "( a , b ) , c",
            FragmentKind::Capture(CaptureKind::Expr),
            &[TokenKind::Comma]
        ),
        5
    );
}

#[test]
fn expr_fragment_does_not_stop_inside_generic_arguments() {
    assert_eq!(
        consumed(
            "a as Vec < i32 , A > , c",
            FragmentKind::Capture(CaptureKind::Expr),
            &[TokenKind::Comma]
        ),
        8
    );
}

#[test]
fn expr_fragment_does_not_stop_inside_a_block() {
    assert_eq!(
        consumed(
            "{ let x = ( a , b ) ; x } , c",
            FragmentKind::Capture(CaptureKind::Expr),
            &[TokenKind::Comma]
        ),
        12
    );
}

#[test]
fn type_fragment_stops_after_generic_arguments() {
    assert_eq!(
        consumed(
            "Vec < i32 , A > , i32",
            FragmentKind::Capture(CaptureKind::Ty),
            &[TokenKind::Comma]
        ),
        6
    );
}

#[test]
fn type_fragment_handles_pointer_types() {
    assert_eq!(
        consumed(
            "* i32 , u8",
            FragmentKind::Capture(CaptureKind::Ty),
            &[TokenKind::Comma]
        ),
        2
    );
}

#[test]
fn type_fragment_handles_function_types() {
    assert_eq!(
        consumed(
            "func ( i32 ) -> u8 , i32",
            FragmentKind::Capture(CaptureKind::Ty),
            &[TokenKind::Comma]
        ),
        6
    );
}

#[test]
fn pattern_fragment_stops_at_pipe() {
    assert_eq!(
        consumed(
            "a | b",
            FragmentKind::Capture(CaptureKind::Pat),
            &[TokenKind::Pipe]
        ),
        1
    );
}

#[test]
fn pattern_fragment_stops_at_fat_arrow() {
    assert_eq!(
        consumed(
            "a => b",
            FragmentKind::Capture(CaptureKind::Pat),
            &[TokenKind::FatArrow]
        ),
        1
    );
}

#[test]
fn path_fragment_with_generics() {
    assert_eq!(
        consumed("Vec < i32 >", FragmentKind::Capture(CaptureKind::Path), &[]),
        4
    );
}

#[test]
fn ident_fragment_rejects_a_keyword() {
    let (fixture, result) = probe("func", FragmentKind::Capture(CaptureKind::Ident), &[]);
    assert!(result.is_err());
    assert!(fixture.diagnostics().is_empty(), "a probe reports nothing");
}

#[test]
fn literal_fragment_accepts_an_integer() {
    assert_eq!(
        consumed("1", FragmentKind::Capture(CaptureKind::Literal), &[]),
        1
    );
}

#[test]
fn literal_fragment_accepts_true_false_string_and_char() {
    for source in ["true", "false", "\"text\"", "'c'"] {
        assert_eq!(
            consumed(source, FragmentKind::Capture(CaptureKind::Literal), &[]),
            1,
            "{source} is one literal"
        );
    }
}

#[test]
fn literal_fragment_rejects_a_leading_minus() {
    let (fixture, result) = probe("- 1", FragmentKind::Capture(CaptureKind::Literal), &[]);
    assert!(result.is_err());
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn vis_fragment_accepts_public_internal_private() {
    for source in ["public", "internal", "private"] {
        assert_eq!(
            consumed(source, FragmentKind::Capture(CaptureKind::Vis), &[]),
            1
        );
    }
}

#[test]
fn vis_fragment_rejects_an_empty_or_unsafe_prefix() {
    assert!(
        probe("", FragmentKind::Capture(CaptureKind::Vis), &[])
            .1
            .is_err()
    );
    assert!(
        probe("unsafe", FragmentKind::Capture(CaptureKind::Vis), &[])
            .1
            .is_err()
    );
}

#[test]
fn attr_fragment_accepts_cfg_and_test() {
    assert_eq!(
        consumed(
            "@ cfg ( test )",
            FragmentKind::Capture(CaptureKind::Attr),
            &[]
        ),
        5
    );
    assert_eq!(
        consumed("@ test", FragmentKind::Capture(CaptureKind::Attr), &[]),
        2
    );
}

#[test]
fn attr_fragment_rejects_a_bare_at() {
    assert!(
        probe("@", FragmentKind::Capture(CaptureKind::Attr), &[])
            .1
            .is_err()
    );
}

#[test]
fn tt_fragment_accepts_one_token_or_group() {
    assert_eq!(
        consumed("a", FragmentKind::Capture(CaptureKind::Tt), &[]),
        1
    );
    assert_eq!(
        consumed("( a )", FragmentKind::Capture(CaptureKind::Tt), &[]),
        3
    );
}

#[test]
fn ident_fragment_rejects_underscore() {
    assert!(
        probe("_", FragmentKind::Capture(CaptureKind::Ident), &[])
            .1
            .is_err()
    );
}

#[test]
fn block_fragment_returns_a_block() {
    let fragment = fragment("{ a }", FragmentKind::Capture(CaptureKind::Block));
    assert!(matches!(fragment.root, FragmentRoot::Block(_)));
    assert_eq!(fragment.consumed, 3);
}

#[test]
fn item_list_fragment_returns_each_item() {
    let fragment = fragment("func a ( ) { } func b ( ) { }", FragmentKind::Items);
    match fragment.root {
        FragmentRoot::Items(items) => assert_eq!(items.len(), 2),
        other => panic!("expected an item list, got {other:?}"),
    }
}

#[test]
fn stmt_list_fragment_returns_each_statement() {
    let fragment = fragment("a ; b ;", FragmentKind::Stmts);
    match fragment.root {
        FragmentRoot::Stmts(stmts) => assert_eq!(stmts.len(), 2),
        other => panic!("expected a statement list, got {other:?}"),
    }
}

#[test]
fn an_empty_expr_fragment_fails() {
    assert!(
        probe("", FragmentKind::Capture(CaptureKind::Expr), &[])
            .1
            .is_err()
    );
}

#[test]
fn leftover_tokens_fail_the_fragment() {
    let fixture = Fixture::new("1 2");
    let tokens = fixture.tokens();
    let _ = parse_fragment(
        FragmentKind::Capture(CaptureKind::Expr),
        &tokens,
        &fixture.dcx,
        &fixture.interner,
    );
    fixture.expect("E2206", "unexpected");
}

#[test]
fn a_probe_attempt_emits_no_user_diagnostic() {
    let fixture = Fixture::new("func");
    let tokens = fixture.tokens();
    let _ = try_parse_fragment(
        FragmentKind::Capture(CaptureKind::Ident),
        &tokens,
        StopSet::new(),
        &fixture.interner,
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_probe_failure_is_reported_as_false() {
    let (_, result) = probe("- 1", FragmentKind::Capture(CaptureKind::Literal), &[]);
    assert!(result.is_err(), "a literal capture takes one literal");
}

#[test]
fn a_probe_success_returns_a_complete_fragment() {
    let fixture = Fixture::new("a + b");
    let tokens = fixture.tokens();
    let fragment = try_parse_fragment(
        FragmentKind::Capture(CaptureKind::Expr),
        &tokens,
        StopSet::new(),
        &fixture.interner,
    )
    .expect("the fragment parses");
    assert_eq!(fragment.consumed, tokens.len());
}

#[test]
fn fragment_ast_ids_are_local_to_the_fragment() {
    let fragment = fragment("a + b", FragmentKind::Capture(CaptureKind::Expr));
    assert!(
        fragment.ast.program().items().is_empty(),
        "a fragment is not a program"
    );
    let FragmentRoot::Expr(_id) = fragment.root else {
        panic!("expected an expression root");
    };
    assert_eq!(fragment.ast.expr_arena().len(), 3);
}

#[test]
fn fragment_spans_may_cross_template_and_caller_files() {
    let fixture = Fixture::new("a");
    let mut tokens = fixture.tokens();
    tokens.extend(fixture.tokens_of("+ b"));
    let fragment = try_parse_fragment(
        FragmentKind::Capture(CaptureKind::Expr),
        &tokens,
        StopSet::new(),
        &fixture.interner,
    )
    .expect("an expression may mix files");
    let FragmentRoot::Expr(id) = fragment.root else {
        panic!("expected an expression");
    };
    let span = fragment.ast.expr(id).span;
    assert_eq!(
        span.file(),
        fixture.file.id(),
        "the root span is attributed to the file of its first token"
    );
    assert!(
        span.hi().to_u32() <= fixture.file.len(),
        "the root span never claims bytes outside its file"
    );
}

#[test]
fn a_fragment_with_mixed_spans_lowers() {
    let fixture = Fixture::new("f ( a ,");
    let mut tokens = fixture.tokens();
    let trailing = fixture.tokens_of("b )");
    tokens.extend(trailing);
    let fragment = try_parse_fragment(
        FragmentKind::Capture(CaptureKind::Expr),
        &tokens,
        StopSet::new(),
        &fixture.interner,
    )
    .expect("a call assembled from two files parses");
    assert!(matches!(fragment.root, FragmentRoot::Expr(_)));
}

#[test]
fn fragment_nodes_keep_the_file_of_their_tokens() {
    let fixture = Fixture::new("a");
    let mut tokens = fixture.tokens();
    tokens.extend(fixture.tokens_of("+ b"));
    let fragment = try_parse_fragment(
        FragmentKind::Capture(CaptureKind::Expr),
        &tokens,
        StopSet::new(),
        &fixture.interner,
    )
    .expect("the fragment parses");
    let FragmentRoot::Expr(id) = fragment.root else {
        panic!("expected an expression");
    };
    assert!(
        fixture.map.file_of(fragment.ast.expr(id).span).is_some(),
        "the fragment root names one of the files it was assembled from"
    );
    let files: std::collections::BTreeSet<_> = fragment
        .ast
        .expr_arena()
        .iter()
        .map(|expression| expression.span.file())
        .collect();
    assert!(
        files.len() >= 2,
        "nodes assembled from two files keep both file ids"
    );
}

#[test]
fn fragment_reachability_invariant_holds() {
    let fixture = Fixture::new("func a ( ) { }");
    let tokens = fixture.tokens();
    let fragment = try_parse_fragment(
        FragmentKind::Items,
        &tokens,
        StopSet::new(),
        &fixture.interner,
    )
    .expect("the item list parses");
    assert_invariants(&fixture, &fragment.ast);
}

#[test]
fn an_expr_template_accepts_expr_and_tt_holes() {
    let (_, _, _, expr) = validate("[ H ]", MacroKind::Expr, &[("H", CaptureKind::Expr)]);
    assert!(expr.is_ok());
    let (_, _, _, tt) = validate("[ H ]", MacroKind::Expr, &[("H", CaptureKind::Tt)]);
    assert!(tt.is_ok());
}

#[test]
fn an_expr_template_rejects_a_ty_hole() {
    let (_, _, _, result) = validate("[ H ]", MacroKind::Expr, &[("H", CaptureKind::Ty)]);
    let error = result.expect_err("a type hole is not an expression");
    assert_eq!(code(&error), "E2207");
}

#[test]
fn a_type_template_accepts_a_path_hole() {
    let (_, _, _, result) = validate("[ H ]", MacroKind::Ty, &[("H", CaptureKind::Path)]);
    assert!(result.is_ok());
}

#[test]
fn a_pattern_template_accepts_a_pat_hole() {
    let (_, _, _, result) = validate("[ H ]", MacroKind::Pat, &[("H", CaptureKind::Pat)]);
    assert!(result.is_ok());
}

#[test]
fn an_item_template_accepts_a_vis_hole() {
    let (_, _, _, result) = validate(
        "H func f ( ) { }",
        MacroKind::Item,
        &[("H", CaptureKind::Vis)],
    );
    assert!(
        result.is_ok(),
        "{:?}",
        result.as_ref().err().map(|error| error.message.clone())
    );
}

#[test]
fn a_stmt_template_accepts_a_stmt_hole() {
    let (_, _, _, result) = validate("H", MacroKind::Stmt, &[("H", CaptureKind::Stmt)]);
    assert!(result.is_ok());
}

#[test]
fn a_hole_inside_a_nested_group_is_position_checked() {
    let (_, _, _, result) = validate("( [ H ] )", MacroKind::Expr, &[("H", CaptureKind::Ty)]);
    let error = result.expect_err("a type hole inside groups is still a type");
    assert_eq!(code(&error), "E2207");
}

#[test]
fn a_repetition_body_is_validated_once() {
    // The engine unrolls a repetition before validation, so the body is checked
    // as the single construct it stands for, once, whatever the count is.
    let (fixture, tokens, table, first) =
        validate("[ H ]", MacroKind::Expr, &[("H", CaptureKind::Expr)]);
    assert!(first.is_ok());
    let again = validate_template(MacroKind::Expr, &tokens, &table, &fixture.interner);
    assert!(again.is_ok());
}

#[test]
fn an_identifier_hole_in_a_field_name_is_legal() {
    let (_, _, _, result) = validate(
        "func f ( H : i32 ) { }",
        MacroKind::Item,
        &[("H", CaptureKind::Ident)],
    );
    assert!(result.is_ok());
}

#[test]
fn a_single_item_fragment_accepts_exactly_one_item() {
    let fixture = Fixture::new("public struct A { x: i32 }");
    let tokens = fixture.tokens();
    let fragment = parse_fragment(FragmentKind::Item, &tokens, &fixture.dcx, &fixture.interner);
    fixture.assert_clean();
    assert!(matches!(fragment.root, FragmentRoot::Item(_)));
    assert_eq!(fragment.consumed, tokens.len());
}

#[test]
fn a_single_item_fragment_rejects_a_trailing_item() {
    let fixture = Fixture::new("struct A {} struct B {}");
    let tokens = fixture.tokens();
    let fragment = parse_fragment(FragmentKind::Item, &tokens, &fixture.dcx, &fixture.interner);
    fixture.expect("E2206", "unexpected");
    assert!(matches!(fragment.root, FragmentRoot::Item(_)));
}

#[test]
fn a_field_fragment_parses_one_named_field() {
    let (fixture, fragment) = fragment_with_fixture("x: i32", FragmentKind::Field);
    let FragmentRoot::Field(id) = fragment.root else {
        panic!("the root is a named field");
    };
    let field = fragment.ast.field(id);
    assert_eq!(fixture.symbol(field.name), "x");
    assert_eq!(fragment.consumed, 3);

    let (fixture, attributed) = fragment_with_fixture("@test public y: bool", FragmentKind::Field);
    let FragmentRoot::Field(id) = attributed.root else {
        panic!("the attributed root is a named field");
    };
    let field = attributed.ast.field(id);
    assert_eq!(fixture.symbol(field.name), "y");
    assert_eq!(field.attributes.len(), 1);
    assert_eq!(field.visibility, seal_ast::Visibility::Public);
}

#[test]
fn a_field_fragment_parses_a_tuple_field() {
    let fragment = fragment("i32", FragmentKind::Field);
    assert!(matches!(fragment.root, FragmentRoot::TupleField(_)));
    assert_eq!(fragment.consumed, 1);
}

#[test]
fn a_field_fragment_rejects_a_trailing_token() {
    let fixture = Fixture::new("x: i32 y: i32");
    let tokens = fixture.tokens();
    let fragment = parse_fragment(
        FragmentKind::Field,
        &tokens,
        &fixture.dcx,
        &fixture.interner,
    );
    fixture.expect("E2206", "unexpected");
    assert!(matches!(fragment.root, FragmentRoot::Field(_)));
}

#[test]
fn a_variant_fragment_parses_unit_tuple_and_named_variants() {
    for source in ["Unit", "Tuple(i32, bool)", "Named { x: i32 }"] {
        let fragment = fragment(source, FragmentKind::Variant);
        assert!(
            matches!(fragment.root, FragmentRoot::Variant(_)),
            "{source} is a variant"
        );
    }
}

#[test]
fn a_param_fragment_parses_self_and_ordinary_parameters() {
    for (source, expected) in [
        ("self: Cursor", "self"),
        ("self", "self"),
        ("*self", "self"),
        ("*mut self", "self"),
        ("value: i32", "value"),
    ] {
        let (fixture, fragment) = fragment_with_fixture(source, FragmentKind::Param);
        let FragmentRoot::Param(id) = fragment.root else {
            panic!("{source} is a parameter");
        };
        let binding = fragment
            .ast
            .param_binding(id)
            .expect("the parameter fragment is a simple binding");
        assert_eq!(fixture.symbol(binding.name), expected);
    }

    let (_, fragment) = fragment_with_fixture("*mut self", FragmentKind::Param);
    let FragmentRoot::Param(id) = fragment.root else {
        panic!("the shorthand is a parameter");
    };
    let param = fragment.ast.param(id);
    let seal_ast::TypeKind::Pointer {
        pointee, mutable, ..
    } = &fragment.ast.ty(param.ty).kind
    else {
        panic!("the shorthand is a mutable reference");
    };
    assert!(*mutable);
    let seal_ast::TypeKind::Path(path) = &fragment.ast.ty(*pointee).kind else {
        panic!("the pointee is `Self`");
    };
    let binding = fragment
        .ast
        .param_binding(id)
        .expect("the shorthand parameter is a simple binding");
    assert_eq!(path.name_span, binding.name_span);
}

#[test]
fn a_generic_param_fragment_parses_bounds_and_defaults() {
    let (fixture, fragment) =
        fragment_with_fixture("T: Copy + Clone = i32", FragmentKind::GenericParam);
    let FragmentRoot::GenericParam(id) = fragment.root else {
        panic!("the root is a generic parameter");
    };
    let param = fragment.ast.generic_param(id);
    assert_eq!(fixture.symbol(param.name), "T");
    assert_eq!(param.bounds().len(), 2);
    assert!(param.type_default().is_some());
}

#[test]
fn a_where_clause_fragment_parses_one_predicate_list() {
    let fragment = fragment("where T: Copy, U: Clone", FragmentKind::WhereClause);
    let FragmentRoot::WhereClause(clause) = fragment.root else {
        panic!("the root is a where clause");
    };
    assert_eq!(clause.predicates.len(), 2);
}

#[test]
fn an_attribute_fragment_parses_one_attribute() {
    let (fixture, fragment) = fragment_with_fixture("@deprecated", FragmentKind::Attribute);
    let FragmentRoot::Attr(attribute) = fragment.root else {
        panic!("the root is an attribute");
    };
    assert_eq!(fixture.symbol(attribute.name), "deprecated");
    assert_eq!(fragment.consumed, 2);
}

#[test]
fn a_tt_hole_is_accepted_everywhere() {
    for (source, kind) in [
        ("[ H ]", MacroKind::Expr),
        ("[ H ]", MacroKind::Ty),
        ("[ H ]", MacroKind::Pat),
        ("H", MacroKind::Stmt),
        ("H", MacroKind::Item),
    ] {
        let (_, _, _, result) = validate(source, kind, &[("H", CaptureKind::Tt)]);
        assert!(result.is_ok(), "tt is accepted as {kind:?} in {source}");
    }
}

#[test]
fn stmt_fragments_parse_pattern_bindings_and_let_else() {
    let parsed = fragment(
        "let Point { x, y } = value;",
        FragmentKind::Capture(CaptureKind::Stmt),
    );
    let FragmentRoot::Stmt(statement) = parsed.root else {
        panic!("expected a statement fragment");
    };
    assert!(matches!(
        parsed.ast.stmt(statement).kind,
        seal_ast::StmtKind::Let(_)
    ));

    let parsed = fragment(
        "let Some(value) = option else { return; };",
        FragmentKind::Capture(CaptureKind::Stmt),
    );
    let FragmentRoot::Stmt(statement) = parsed.root else {
        panic!("expected a statement fragment");
    };
    let seal_ast::StmtKind::Let(binding) = &parsed.ast.stmt(statement).kind else {
        panic!("expected a let statement");
    };
    assert!(binding.else_block.is_some());
}

#[test]
fn param_fragments_parse_pattern_parameters() {
    let parsed = fragment("Point { x, y }: Point", FragmentKind::Param);
    let FragmentRoot::Param(id) = parsed.root else {
        panic!("expected a parameter fragment");
    };
    let param = parsed.ast.param(id);
    assert!(matches!(
        parsed.ast.pattern(param.pattern).kind,
        seal_ast::PatternKind::Struct { .. }
    ));

    let parsed = fragment("(left, right): (i32, i32)", FragmentKind::Param);
    let FragmentRoot::Param(id) = parsed.root else {
        panic!("expected a parameter fragment");
    };
    assert!(matches!(
        parsed.ast.pattern(parsed.ast.param(id).pattern).kind,
        seal_ast::PatternKind::Tuple(_)
    ));
}

#[test]
fn templates_accept_pat_holes_in_binding_positions() {
    let (_, _, _, result) = validate("let H = 1 ;", MacroKind::Stmt, &[("H", CaptureKind::Pat)]);
    assert!(
        result.is_ok(),
        "{:?}",
        result.err().map(|error| error.message)
    );

    let (_, _, _, result) = validate(
        "let H = option else { return ; } ;",
        MacroKind::Stmt,
        &[("H", CaptureKind::Pat)],
    );
    assert!(
        result.is_ok(),
        "{:?}",
        result.err().map(|error| error.message)
    );

    let (_, _, _, result) = validate(
        "func f ( H : i32 ) { }",
        MacroKind::Item,
        &[("H", CaptureKind::Pat)],
    );
    assert!(
        result.is_ok(),
        "{:?}",
        result.err().map(|error| error.message)
    );

    let (_, _, _, result) = validate("| H | 0", MacroKind::Expr, &[("H", CaptureKind::Pat)]);
    assert!(
        result.is_ok(),
        "{:?}",
        result.err().map(|error| error.message)
    );
}
