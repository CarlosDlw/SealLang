//! Capture extents: where each capture kind starts and ends.
//!
//! Every test here observes the capture the way a caller would: the emitted
//! template shows exactly the tokens the capture supplied. `expr` and `pat`
//! holes are parenthesized by the template, so the expectation includes the
//! parentheses.

use seal_ast::MacroKind;
use seal_symbol::SyntaxContextId;

use super::support::Fixture;

fn expr_rule(fixture: &Fixture, rule: &str, call: &str, expected: &str) {
    let definition = fixture.definition(MacroKind::Expr, &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.assert_spelling(&expansion.tokens, expected);
}

fn ty_rule(fixture: &Fixture, rule: &str, call: &str, expected: &str) {
    let definition = fixture.definition(MacroKind::Ty, &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.assert_spelling(&expansion.tokens, expected);
}

fn pat_rule(fixture: &Fixture, rule: &str, call: &str, expected: &str) {
    let definition = fixture.definition(MacroKind::Pat, &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.assert_spelling(&expansion.tokens, expected);
}

fn item_rule(fixture: &Fixture, rule: &str, call: &str, expected: &str) {
    let definition = fixture.definition(MacroKind::Item, &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.assert_spelling(&expansion.tokens, expected);
}

fn stmt_rule(fixture: &Fixture, rule: &str, call: &str, expected: &str) {
    let definition = fixture.definition(MacroKind::Stmt, &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.assert_spelling(&expansion.tokens, expected);
}

#[test]
fn expr_before_a_comma() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr ,) => [ $e ]",
        "a + b ,",
        "[ ( a + b ) ]",
    );
}

#[test]
fn expr_before_a_plus_literal() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr + $f:expr) => { $e ; $f }",
        "a + b",
        "{ ( a ) ; ( b ) }",
    );
}

#[test]
fn expr_before_a_bracket_group() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr [ $i:expr ]) => { $e ; $i }",
        "a [ b ]",
        "{ ( a ) ; ( b ) }",
    );
}

#[test]
fn expr_at_the_end_of_a_group() {
    let fixture = Fixture::new();
    expr_rule(&fixture, "($e:expr) => [ $e ]", "a + b", "[ ( a + b ) ]");
}

#[test]
fn expr_before_a_repetition_leading_comma() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr $(, $f:expr)*) => { $e ; $( $f ; )* }",
        "a , b , c",
        "{ ( a ) ; ( b ) ; ( c ) ; }",
    );
}

#[test]
fn expr_stops_at_a_top_level_operator_even_when_it_would_parse() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr * $f:expr) => { $e ; $f }",
        "a * b",
        "{ ( a ) ; ( b ) }",
    );
}

#[test]
fn expr_does_not_stop_inside_parentheses() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr ,) => [ $e ]",
        "( a , b ) ,",
        "[ ( ( a , b ) ) ]",
    );
}

#[test]
fn expr_does_not_stop_inside_an_array() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr ,) => [ $e ]",
        "[ a , b ] ,",
        "[ ( [ a , b ] ) ]",
    );
}

#[test]
fn expr_does_not_stop_inside_a_block() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr ,) => [ $e ]",
        "{ a } ,",
        "[ ( { a } ) ]",
    );
}

#[test]
fn expr_does_not_stop_inside_a_struct_literal() {
    let fixture = Fixture::new();
    expr_rule(
        &fixture,
        "($e:expr ,) => [ $e ]",
        "Point { x : 1 , y : 2 } ,",
        "[ ( Point { x : 1 , y : 2 } ) ]",
    );
}

#[test]
fn ty_comma_after_generic_arguments() {
    let fixture = Fixture::new();
    ty_rule(
        &fixture,
        "($t:ty ,) => [ $t ]",
        "Result < i32 , Error > ,",
        "[ Result < i32 , Error > ]",
    );
}

#[test]
fn ty_star_boundary() {
    let fixture = Fixture::new();
    ty_rule(
        &fixture,
        "($t:ty * $u:ty) => ( $t , $u )",
        "Vec < i32 > * i8",
        "( Vec < i32 > , i8 )",
    );
}

#[test]
fn ty_arrow_boundary() {
    let fixture = Fixture::new();
    ty_rule(
        &fixture,
        "($t:ty -> $u:ty) => ( $t , $u )",
        "i8 -> u8",
        "( i8 , u8 )",
    );
}

#[test]
fn pat_pipe_boundary() {
    let fixture = Fixture::new();
    pat_rule(
        &fixture,
        "($p:pat | $q:pat) => ( $p , $q )",
        "a | b",
        "( ( a ) , ( b ) )",
    );
}

#[test]
fn pat_fat_arrow_boundary() {
    let fixture = Fixture::new();
    pat_rule(
        &fixture,
        "($p:pat => $q:pat) => ( $p , $q )",
        "a => b",
        "( ( a ) , ( b ) )",
    );
}

#[test]
fn path_comma_boundary() {
    let fixture = Fixture::new();
    expr_rule(&fixture, "($p:path ,) => [ $p ]", "a :: b ,", "[ a :: b ]");
}

#[test]
fn ident_is_one_token() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($i:ident) => [ $i ]"]);
    let expansion = fixture.call(&definition, "name").ok();
    fixture.assert_spelling(&expansion.tokens, "[ name ]");
    assert!(fixture.call(&definition, "a b").result.is_err());
}

#[test]
fn literal_is_one_token() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($l:literal) => [ $l ]"]);
    let expansion = fixture.call(&definition, "1").ok();
    fixture.assert_spelling(&expansion.tokens, "[ 1 ]");
    assert!(fixture.call(&definition, "1 2").result.is_err());
}

#[test]
fn vis_is_exactly_one_visibility_word() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["($v:vis) => $v func g ( ) { }"]);
    let expansion = fixture.call(&definition, "public").ok();
    fixture.assert_spelling(&expansion.tokens, "public func g ( ) { }");
    assert!(fixture.call(&definition, "public private").result.is_err());
    assert!(fixture.call(&definition, "unsafe").result.is_err());
}

#[test]
fn tt_is_one_tree() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($t:tt) => [ $t ]"]);
    let group = fixture.call(&definition, "( a )").ok();
    fixture.assert_spelling(&group.tokens, "[ ( a ) ]");
    let single = fixture.call(&definition, "a").ok();
    fixture.assert_spelling(&single.tokens, "[ a ]");
    assert!(fixture.call(&definition, "a b").result.is_err());
}

#[test]
fn block_is_one_braced_group() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($b:block) => [ $b ]"]);
    let expansion = fixture.call(&definition, "{ a }").ok();
    fixture.assert_spelling(&expansion.tokens, "[ { a } ]");
    assert!(fixture.call(&definition, "a").result.is_err());
}

#[test]
fn attr_is_one_attribute() {
    let fixture = Fixture::new();
    item_rule(
        &fixture,
        "($a:attr) => $a func f () { }",
        "@ cfg ( test )",
        "@ cfg ( test ) func f ( ) { }",
    );
}

#[test]
fn item_is_self_delimiting() {
    let fixture = Fixture::new();
    item_rule(
        &fixture,
        "($i:item $j:item) => $i $j",
        "func a ( ) { } func b ( ) { }",
        "func a ( ) { } func b ( ) { }",
    );
}

#[test]
fn stmt_is_self_delimiting() {
    let fixture = Fixture::new();
    stmt_rule(&fixture, "($s:stmt $t:stmt) => $s $t", "a ; b ;", "a ; b ;");
}

#[test]
fn two_adjacent_tt_captures_are_legal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($a:tt $b:tt) => { $a ; $b }"]);
    let expansion = fixture.call(&definition, "a b").ok();
    fixture.assert_spelling(&expansion.tokens, "{ a ; b }");
}

#[test]
fn two_adjacent_ident_captures_are_legal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($a:ident $b:ident) => { $a ; $b }"]);
    let expansion = fixture.call(&definition, "a b").ok();
    fixture.assert_spelling(&expansion.tokens, "{ a ; b }");
}

#[test]
fn two_adjacent_item_captures_are_legal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["($i:item $j:item) => $i $j"]);
    assert_eq!(definition.rules[0].captures.len(), 2);
}

#[test]
fn two_adjacent_expr_captures_are_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(MacroKind::Expr, &["($a:expr $b:expr) => [ $a ]"], "E2202");
}

#[test]
fn an_expr_before_a_capture_leading_repetition_is_e2202() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(
        MacroKind::Expr,
        &["($e:expr $( $f:expr )*) => [ $e ]"],
        "E2202",
    );
}

#[test]
fn an_expr_before_a_literal_leading_repetition_is_bounded() {
    let fixture = Fixture::new();
    let compiled = fixture
        .try_definition(MacroKind::Expr, &["($e:expr $(, $f:expr)*) => [ $e ]"])
        .expect("a literal-led repetition bounds the capture");
    assert_eq!(compiled.definition.rules[0].captures.len(), 2);
}

#[test]
fn a_zero_token_fragment_fails_the_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    assert!(fixture.call(&definition, "").result.is_err());
    assert!(fixture.call(&definition, ", ").result.is_err());
}

#[test]
fn an_item_capture_of_two_items_fails_the_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["($i:item) => $i"]);
    assert!(
        fixture
            .call(&definition, "func a () { } func b () { }")
            .result
            .is_err()
    );
}

#[test]
fn a_stmt_capture_of_two_statements_fails_the_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Stmt, &["($s:stmt) => $s"]);
    assert!(fixture.call(&definition, "a ; b ;").result.is_err());
}

#[test]
fn a_block_capture_is_exactly_one_braced_group() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($b:block) => [ $b ]"]);
    assert!(fixture.call(&definition, "{ a } { b }").result.is_err());
}

#[test]
fn a_capture_keeps_the_caller_context_and_spans() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = crate::Expander::new(&fixture.interner);
    let (caller, _) = expander.hygiene_mut().fresh(crate::DefSiteId::ROOT);
    assert_ne!(caller, SyntaxContextId::ROOT);
    let original = fixture.tokens("value")[0];
    let expansion = fixture
        .expand_in(&mut expander, &definition, "value", Some(caller), None)
        .expect("the expansion succeeds");
    let inner = expansion
        .tokens
        .iter()
        .find(|token| token.kind == original.kind)
        .expect("the capture is emitted");
    assert_eq!(
        inner.ctx, original.ctx,
        "a captured token keeps its own context"
    );
    assert_eq!(
        inner.span, original.span,
        "a captured token keeps its call-site span"
    );
    assert_ne!(
        expansion.ctx, original.ctx,
        "template body tokens get a fresh expansion context"
    );
    let body_token = expansion
        .tokens
        .iter()
        .find(|token| token.kind == seal_lexer::TokenKind::LBracket)
        .expect("the template's bracket is emitted");
    assert_eq!(
        body_token.ctx, expansion.ctx,
        "a template body token carries the expansion context"
    );
}
