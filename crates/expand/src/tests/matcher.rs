//! Matcher literals, groups, rule order, and rejection.

use seal_ast::MacroKind;

use super::support::Fixture;
use crate::{ExpandError, Lint, MatchOutcome, Value};

fn expr() -> MacroKind {
    MacroKind::Expr
}

#[test]
fn an_empty_rule_matches_only_empty_input() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["() => 1"]);
    assert!(fixture.call(&definition, "").result.is_ok());
    let error = fixture.call(&definition, "2").err();
    assert_eq!(error.code().code(), "E2222");
}

#[test]
fn a_literal_identifier_matches_the_same_symbol() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(foo) => 1"]);
    assert!(fixture.call(&definition, "foo").result.is_ok());
    assert!(fixture.call(&definition, "bar").result.is_err());
}

#[test]
fn a_keyword_matches_only_that_keyword() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(func) => 1"]);
    assert!(fixture.call(&definition, "func").result.is_ok());
    assert!(fixture.call(&definition, "struct").result.is_err());
}

#[test]
fn a_literal_token_matches_kind_and_value() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(1) => 1"]);
    assert!(fixture.call(&definition, "1").result.is_ok());
    assert!(fixture.call(&definition, "2").result.is_err());
}

#[test]
fn int_literals_compare_value_and_suffix() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(1u8) => 1"]);
    assert!(fixture.call(&definition, "1u8").result.is_ok());
    assert!(fixture.call(&definition, "1u16").result.is_err());
    assert!(fixture.call(&definition, "1").result.is_err());
}

#[test]
fn string_literals_compare_cooked_contents() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(\"a\\n\") => 1"]);
    assert!(fixture.call(&definition, "\"a\\n\"").result.is_ok());
    assert!(fixture.call(&definition, "\"a\\t\"").result.is_err());
}

#[test]
fn char_literals_compare_the_scalar() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["('a') => 1"]);
    assert!(fixture.call(&definition, "'a'").result.is_ok());
    assert!(fixture.call(&definition, "'b'").result.is_err());
}

#[test]
fn a_group_requires_the_same_delimiter() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["((x)) => 1"]);
    assert!(fixture.call(&definition, "(x)").result.is_ok());
    assert!(fixture.call(&definition, "[x]").result.is_err());
}

#[test]
fn a_paren_matcher_does_not_match_brackets() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["([x]) => 1"]);
    assert!(fixture.call(&definition, "[x]").result.is_ok());
    assert!(fixture.call(&definition, "(x)").result.is_err());
    assert!(fixture.call(&definition, "{x}").result.is_err());
}

#[test]
fn inner_groups_are_matched_recursively() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["((a (b))) => 1"]);
    assert!(fixture.call(&definition, "(a (b))").result.is_ok());
    assert!(fixture.call(&definition, "(a (c))").result.is_err());
    assert!(fixture.call(&definition, "(a b)").result.is_err());
}

#[test]
fn a_nested_literal_sequence_matches() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a b c) => 1"]);
    assert!(fixture.call(&definition, "a b c").result.is_ok());
    assert!(fixture.call(&definition, "a c b").result.is_err());
}

#[test]
fn leftover_input_fails_the_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1"]);
    assert!(fixture.call(&definition, "a b").result.is_err());
}

#[test]
fn a_rule_with_no_nodes_matches_an_empty_group() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["() => 1"]);
    assert!(fixture.call(&definition, "").result.is_ok());
    assert!(fixture.call(&definition, "()").result.is_err());
}

#[test]
fn the_outer_group_is_not_part_of_the_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1"]);
    assert!(fixture.call(&definition, "a").result.is_ok());
    assert!(fixture.call(&definition, "(a)").result.is_err());
}

#[test]
fn a_semicolon_is_a_literal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Stmt, &["(x ;) => { x ; }"]);
    assert!(fixture.call(&definition, "x ;").result.is_ok());
    assert!(fixture.call(&definition, "x").result.is_err());
}

#[test]
fn a_fat_arrow_is_a_literal() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(=>) => 1"]);
    assert!(fixture.call(&definition, "=>").result.is_ok());
    assert!(fixture.call(&definition, "=").result.is_err());
}

#[test]
fn an_identifier_is_compared_by_symbol() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(foo) => 1"]);
    assert!(fixture.call(&definition, "foo").result.is_ok());
    assert!(fixture.call(&definition, "foo").result.is_ok());
    assert!(fixture.call(&definition, "foO").result.is_err());
}

#[test]
fn first_match_wins_over_a_later_broader_rule() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1", "($x:tt) => 2"]);
    let expansion = fixture.call(&definition, "a").ok();
    fixture.assert_spelling(&expansion.tokens, "1");
    let broad = fixture.call(&definition, "b").ok();
    fixture.assert_spelling(&broad.tokens, "2");
}

#[test]
fn an_earlier_broader_rule_shadows_a_later_one() {
    let fixture = Fixture::new();
    let compiled = fixture
        .try_definition(expr(), &["($( $_:tt )*) => 0", "(a) => 1"])
        .expect("the definition is legal");
    assert!(compiled.lints.iter().any(|lint| matches!(
        lint,
        Lint::UnreachableRule {
            rule: 1,
            previous: 0,
            ..
        }
    )));
    assert_eq!(compiled.lints[0].name(), "unreachable_macro_rule");
}

#[test]
fn duplicate_rules_are_rejected() {
    let fixture = Fixture::new();
    let errors = fixture.expect_definition_error(expr(), &["(a) => 1", "(a) => 2"], "E2210");
    assert!(
        errors
            .iter()
            .any(|error| matches!(error, ExpandError::DuplicateRule { .. }))
    );
}

#[test]
fn rules_with_different_capture_names_are_duplicates() {
    let fixture = Fixture::new();
    fixture.expect_definition_error(expr(), &["($x:tt) => { $x }", "($y:tt) => { $y }"], "E2210");
}

#[test]
fn rule_order_is_source_order() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1", "(b) => 2", "(c) => 3"]);
    assert_eq!(definition.rules.len(), 3);
    let mut expander = crate::Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "c", None, None)
        .expect("the third rule matches");
    let record = expander.traces().get(expansion.trace).expect("recorded");
    assert_eq!(record.rule_index, 2);
    fixture.assert_spelling(&expansion.tokens, "3");
}

#[test]
fn a_matched_rule_reports_its_index() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1", "(b) => 2"]);
    let expander = crate::Expander::new(&fixture.interner);
    let mut budget = crate::Budget::new(crate::Limits::LANGUAGE);
    let input = crate::Input::new(fixture.tokens("b"));
    let matched = crate::try_match(&definition.rules, &input, &mut budget, &fixture.interner)
        .expect("matching runs");
    match matched {
        MatchOutcome::Matched { rule, captures } => {
            assert_eq!(rule, 1);
            assert!(captures.value(0).is_none());
        }
        MatchOutcome::NoMatch { .. } => panic!("expected a match"),
    }
    let _ = expander.hygiene();
    assert_eq!(definition.rules[1].captures.len(), 0);
}

#[test]
fn an_unmatched_rule_reports_every_attempt() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["(a) => 1", "(b) => 2"]);
    let input = crate::Input::new(fixture.tokens("c"));
    let mut budget = crate::Budget::new(crate::Limits::LANGUAGE);
    let matched = crate::try_match(&definition.rules, &input, &mut budget, &fixture.interner)
        .expect("matching runs");
    match matched {
        MatchOutcome::NoMatch { attempts } => {
            assert_eq!(attempts.len(), 2);
            assert_eq!(attempts[0].rule, 0);
            assert_eq!(attempts[1].rule, 1);
        }
        MatchOutcome::Matched { .. } => panic!("expected no match"),
    }
}

#[test]
fn a_capture_reports_its_matched_value() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["($x:tt) => { $x }"]);
    let input = crate::Input::new(fixture.tokens("(a b)"));
    let mut budget = crate::Budget::new(crate::Limits::LANGUAGE);
    match crate::try_match(&definition.rules, &input, &mut budget, &fixture.interner)
        .expect("matching runs")
    {
        MatchOutcome::Matched { captures, .. } => match captures.value(0) {
            Some(Value::Leaf(tokens)) => {
                assert_eq!(tokens.len(), 4, "one tt capture keeps both delimiters");
            }
            other => panic!("expected a leaf capture, got {other:?}"),
        },
        MatchOutcome::NoMatch { .. } => panic!("expected a match"),
    }
}
