//! Template emission, hole positions, and identifier templates.

use seal_ast::MacroKind;

use super::support::Fixture;

fn expr() -> MacroKind {
    MacroKind::Expr
}

#[test]
fn a_literal_template_emits_the_same_tokens() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["() => 1 + 2"]);
    let expansion = fixture.call(&definition, "").ok();
    fixture.assert_spelling(&expansion.tokens, "1 + 2");
}

#[test]
fn an_expr_hole_is_parenthesized() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($e:expr) => [ $e ]"]);
    let expansion = fixture.call(&definition, "a + b").ok();
    fixture.assert_spelling(&expansion.tokens, "[ ( a + b ) ]");
}

#[test]
fn a_pat_hole_is_parenthesized() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Pat, &["($p:pat) => ( $p )"]);
    let expansion = fixture.call(&definition, "a | b").ok();
    fixture.assert_spelling(&expansion.tokens, "( ( a | b ) )");
}

#[test]
fn a_ty_hole_is_not_parenthesized() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Ty, &["($t:ty) => [ $t ]"]);
    let expansion = fixture.call(&definition, "i32").ok();
    fixture.assert_spelling(&expansion.tokens, "[ i32 ]");
}

#[test]
fn a_tt_hole_is_raw() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($t:tt) => [ $t ]"]);
    let expansion = fixture.call(&definition, "( a , b )").ok();
    fixture.assert_spelling(&expansion.tokens, "[ ( a , b ) ]");
}

#[test]
fn an_unknown_capture_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => [ $x ]"], "E2208");
}

#[test]
fn an_expr_hole_is_rejected_in_a_type_position() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(MacroKind::Ty, &["($e:expr) => [ $e ]"], "E2207");
}

#[test]
fn a_ty_hole_is_rejected_in_an_expr_position() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($t:ty) => [ $t ]"], "E2207");
}

#[test]
fn an_ident_hole_is_accepted_in_a_name_position() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["($i:ident) => func $i ( ) { }"]);
    let expansion = fixture.call(&definition, "name").ok();
    fixture.assert_spelling(&expansion.tokens, "func name ( ) { }");
}

#[test]
fn a_literal_hole_is_accepted_as_an_array_length() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($n:literal) => [ 0 ; $n ]"]);
    let expansion = fixture.call(&definition, "3").ok();
    fixture.assert_spelling(&expansion.tokens, "[ 0 ; 3 ]");
}

#[test]
fn a_statement_hole_is_rejected_in_an_expression() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($s:stmt) => [ $s ]"], "E2207");
}

#[test]
fn an_item_hole_is_accepted_in_an_item_list() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["($i:item) => $i"]);
    let expansion = fixture.call(&definition, "func f ( ) { }").ok();
    fixture.assert_spelling(&expansion.tokens, "func f ( ) { }");
}

#[test]
fn an_empty_item_template_is_legal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Item, &["() => "]);
    let expansion = fixture.call(&definition, "").ok();
    assert!(expansion.tokens.is_empty());
}

#[test]
fn an_empty_stmt_template_is_legal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Stmt, &["() => "]);
    let expansion = fixture.call(&definition, "").ok();
    assert!(expansion.tokens.is_empty());
}

#[test]
fn an_expr_template_must_be_one_expression() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => 1 2"], "E2206");
}

#[test]
fn a_tt_template_that_does_not_parse_is_reported_at_the_hole() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($a:tt $b:tt) => [ $a $b ]"]);
    let error = fixture.call(&definition, "a b").err();
    assert_eq!(error.code().code(), "E2223");
}

#[test]
fn template_repetition_counts_follow_the_driver() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($( $e:expr ),*) => [ $( $e ),* ]"]);
    let expansion = fixture.call(&definition, "a , b , c").ok();
    fixture.assert_spelling(&expansion.tokens, "[ ( a ) , ( b ) , ( c ) ]");
}

#[test]
fn a_nested_template_repetition_zips_inner_counts() {
    let fixture = Fixture::new();
    let definition = fixture.definition(
        expr(),
        &["($( $( $a:expr )* );*) => [ $( [ $( $a ),* ] ),* ]"],
    );
    let expansion = fixture.call(&definition, "a b ; c").ok();
    fixture.assert_spelling(&expansion.tokens, "[ [ ( a ) , ( b ) ] , [ ( c ) ] ]");
}

#[test]
fn fixed_text_plus_an_ident_hole() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($x:ident) => [ `get_$x` ]"]);
    let expansion = fixture.call(&definition, "value").ok();
    fixture.assert_spelling(&expansion.tokens, "[ get_value ]");
}

#[test]
fn two_holes_concatenate() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($a:ident $b:ident) => [ `$a$b` ]"]);
    let expansion = fixture.call(&definition, "left right").ok();
    fixture.assert_spelling(&expansion.tokens, "[ leftright ]");
}

#[test]
fn an_empty_result_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => [ `` ]"], "E2209");
}

#[test]
fn a_leading_digit_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($x:ident) => [ `1$x` ]"], "E2209");
}

#[test]
fn punctuation_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => [ `a-b` ]"], "E2209");
}

#[test]
fn a_fixed_keyword_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => [ `func` ]"], "E2209");
}
