//! Repetitions in matchers and templates.

use seal_ast::MacroKind;

use super::support::Fixture;
use crate::Limits;

fn expr() -> MacroKind {
    MacroKind::Expr
}

/// Expands a rule whose template is an array of the repeated expression.
fn expansion(fixture: &Fixture, rule: &str, call: &str) -> Vec<String> {
    let definition = fixture.definition(expr(), &[rule]);
    let expansion = fixture.call(&definition, call).ok();
    fixture.spellings(&expansion.tokens)
}

#[test]
fn star_matches_zero_elements() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr ),*) => [ $( $e ),* ]", "");
    assert_eq!(tokens, vec!["[", "]"]);
}

#[test]
fn star_matches_many_elements() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr ),*) => [ $( $e ),* ]", "a , b , c");
    assert_eq!(
        tokens,
        vec![
            "[", "(", "a", ")", ",", "(", "b", ")", ",", "(", "c", ")", "]"
        ]
    );
}

#[test]
fn plus_requires_one_element() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($( $e:expr ),+) => [ $( $e ),* ]"]);
    assert!(fixture.call(&definition, "").result.is_err());
    assert!(fixture.call(&definition, "a").result.is_ok());
}

#[test]
fn question_matches_zero_or_one() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($( $e:expr )?) => [ $( $e ),* ]"]);
    let zero = fixture.call(&definition, "").ok();
    fixture.assert_spelling(&zero.tokens, "[ ]");
    let one = fixture.call(&definition, "a").ok();
    fixture.assert_spelling(&one.tokens, "[ ( a ) ]");
    assert!(fixture.call(&definition, "a b").result.is_err());
}

#[test]
fn separator_is_consumed_between_elements() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr );*) => [ $( $e ),* ]", "a ; b");
    assert_eq!(tokens, vec!["[", "(", "a", ")", ",", "(", "b", ")", "]"]);
}

#[test]
fn no_trailing_separator_is_required() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($( $e:expr ),*) => [ $( $e ),* ]"]);
    assert!(fixture.call(&definition, "a , b").result.is_ok());
    assert!(fixture.call(&definition, "a , b ,").result.is_err());
}

#[test]
fn an_explicit_optional_separator_accepts_a_trailing_one() {
    let fixture = Fixture::new();
    let tokens = expansion(
        &fixture,
        "($( $e:expr ),* $(,)?) => [ $( $e ),* ]",
        "a , b ,",
    );
    assert_eq!(tokens, vec!["[", "(", "a", ")", ",", "(", "b", ")", "]"]);
}

#[test]
fn a_separator_cannot_be_a_delimiter() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $e:expr ) () *) => [ 1 ]"], "E2203");
}

#[test]
fn a_star_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( * $e:expr )*) => [ 1 ]"], "E2203");
}

#[test]
fn a_plus_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( + $e:expr )*) => [ 1 ]"], "E2203");
}

#[test]
fn a_question_mark_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( ? $e:expr )*) => [ 1 ]"], "E2203");
}

#[test]
fn a_double_plus_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( ++ $e:expr )*) => [ 1 ]"], "E2203");
}

#[test]
fn a_multi_token_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $e:expr ) : : *) => [ 1 ]"], "E2203");
}

#[test]
fn an_arrow_separator_is_legal() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr )=>*) => [ $( $e ),* ]", "a => b");
    assert_eq!(tokens, vec!["[", "(", "a", ")", ",", "(", "b", ")", "]"]);
}

#[test]
fn question_rejects_a_separator() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $e:expr ) , ?) => [ 1 ]"], "E2203");
}

#[test]
fn nested_repetitions_match_their_own_levels() {
    let fixture = Fixture::new();
    let tokens = expansion(
        &fixture,
        "($( $( $a:expr )* )*) => [ $( $( $a ),* ),* ]",
        "a b c",
    );
    assert_eq!(
        tokens,
        vec![
            "[", "(", "a", ")", ",", "(", "b", ")", ",", "(", "c", ")", "]"
        ]
    );
}

#[test]
fn a_literal_only_repetition_accepts_a_trailing_comma() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($( $e:expr ),* $(,)?) => [ $( $e ),* ]"]);
    assert!(fixture.call(&definition, "a ,").result.is_ok());
    assert!(fixture.call(&definition, "").result.is_ok());
}

#[test]
fn a_multi_node_body_without_a_separator_is_e2203() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $e:expr ; )*) => [ 1 ]"], "E2203");
}

#[test]
fn a_nested_repetition_body_without_a_separator_is_legal() {
    let fixture = Fixture::new();
    let compiled = fixture
        .try_definition(expr(), &["($( $( $a:tt )* )*) => [ 1 ]"])
        .expect("a single-node body needs no separator");
    assert_eq!(compiled.definition.rules[0].captures.len(), 1);
}

#[test]
fn repetition_backtracks_to_the_last_valid_element() {
    let fixture = Fixture::new();
    let tokens = expansion(
        &fixture,
        "($( $e:expr ),* , $tail:expr) => ( $( $e ),* , $tail )",
        "a , b , c",
    );
    assert_eq!(
        tokens,
        vec![
            "(", "(", "a", ")", ",", "(", "b", ")", ",", "(", "c", ")", ")"
        ]
    );
}

#[test]
fn memoization_does_not_change_the_result() {
    let fixture = Fixture::new();
    let definition = fixture.definition(
        expr(),
        &["($( $e:expr ),* , $tail:expr) => ( $( $e ),* , $tail )"],
    );
    let first = fixture.call(&definition, "a , b , c").ok();
    let second = fixture.call(&definition, "a , b , c").ok();
    assert_eq!(first.tokens, second.tokens);
    let failed = fixture.call(&definition, "a , b , c ,");
    assert!(failed.result.is_err());
    let third = fixture.call(&definition, "a , b , c").ok();
    assert_eq!(first.tokens, third.tokens);
}

#[test]
fn two_repetitions_with_different_counts_are_rejected_at_expansion() {
    let fixture = Fixture::new();
    let definition = fixture.definition(
        expr(),
        &["($( $a:expr ),* ; $( $b:expr ),*) => [ $( ( $a , $b ) ),* ]"],
    );
    let error = fixture.call(&definition, "a ; b , c").err();
    assert_eq!(error.code().code(), "E2228");
}

#[test]
fn a_capture_bound_at_depth_two_drives_depth_one() {
    let fixture = Fixture::new();
    let tokens = expansion(
        &fixture,
        "($( $( $a:expr )* )*) => [ $( $( $a ),* ),* ]",
        "a b",
    );
    assert_eq!(tokens, vec!["[", "(", "a", ")", ",", "(", "b", ")", "]"]);
}

#[test]
fn a_shallow_capture_repeats_unchanged_in_a_deep_repetition() {
    let fixture = Fixture::new();
    let tokens = expansion(
        &fixture,
        "($v:ident $( $e:expr ),*) => [ $( f ( $v , $e ) ),* ]",
        "v a , b",
    );
    assert_eq!(
        tokens,
        vec![
            "[", "f", "(", "v", ",", "(", "a", ")", ")", ",", "f", "(", "v", ",", "(", "b", ")",
            ")", "]",
        ]
    );
}

#[test]
fn a_deep_capture_cannot_be_used_shallow() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $a:tt )*) => [ $a ]"], "E2205");
}

#[test]
fn a_template_repetition_without_a_driver_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["() => [ $( )* ]"], "E2205");
}

#[test]
fn an_empty_list_with_a_separator() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr ),*) => [ $( $e ),* ]", "");
    assert_eq!(tokens, vec!["[", "]"]);
}

#[test]
fn one_element_with_a_separator() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr ),*) => [ $( $e ),* ]", "a");
    assert_eq!(tokens, vec!["[", "(", "a", ")", "]"]);
}

#[test]
fn many_elements_with_a_separator() {
    let fixture = Fixture::new();
    let tokens = expansion(&fixture, "($( $e:expr ),*) => [ $( $e ),* ]", "a , b");
    assert_eq!(tokens, vec!["[", "(", "a", ")", ",", "(", "b", ")", "]"]);
}

#[test]
fn repetition_depth_limit_is_sixteen() {
    let fixture = Fixture::new();
    let depth = usize::from(Limits::LANGUAGE.repetition_depth);
    let rule = format!(
        "({}$a:tt{}*) => [ 1 ]",
        "$(".repeat(depth),
        ")*".repeat(depth)
    );
    let compiled = fixture
        .try_definition(expr(), &[rule.as_str()])
        .expect("depth sixteen is accepted");
    assert_eq!(compiled.definition.rules.len(), 1);
}

#[test]
fn depth_seventeen_is_rejected() {
    let fixture = Fixture::new();
    let depth = usize::from(Limits::LANGUAGE.repetition_depth) + 1;
    let rule = format!(
        "({}$a:tt{}*) => [ 1 ]",
        "$(".repeat(depth),
        ")*".repeat(depth)
    );
    fixture.expect_definition_error(expr(), &[rule.as_str()], "E2205");
}

#[test]
fn a_literal_only_template_repetition_is_rejected() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($( $a:tt )*) => [ $( 1 ),* ]"], "E2205");
}
