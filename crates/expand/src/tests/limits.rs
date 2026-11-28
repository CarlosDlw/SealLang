//! Language limits: rules, matcher size, budgets, and depth.

use seal_ast::MacroKind;

use super::support::Fixture;
use crate::Limits;

fn expr() -> MacroKind {
    MacroKind::Expr
}

#[test]
fn rules_256_is_the_boundary() {
    let fixture = Fixture::new();
    let rules: Vec<String> = (0..Limits::LANGUAGE.rules)
        .map(|index| format!("({}) => 1", index + 1))
        .collect();
    let rules: Vec<&str> = rules.iter().map(String::as_str).collect();
    let compiled = fixture
        .try_definition(expr(), &rules)
        .expect("256 rules are accepted");
    assert_eq!(compiled.definition.rules.len(), Limits::LANGUAGE.rules);
}

#[test]
fn rules_257_is_rejected() {
    let fixture = Fixture::new();
    let rules: Vec<String> = (0..=Limits::LANGUAGE.rules)
        .map(|index| format!("({}) => 1", index + 1))
        .collect();
    let rules: Vec<&str> = rules.iter().map(String::as_str).collect();
    let errors = fixture
        .try_definition(expr(), &rules)
        .expect_err("257 rules are rejected");
    assert!(errors.iter().any(|error| error.code().code() == "E2225"));
}

#[test]
fn matcher_4096_tokens_is_the_boundary() {
    let fixture = Fixture::new();
    let matcher = "1 ".repeat(Limits::LANGUAGE.matcher_tokens);
    let rule = format!("({matcher}) => 1");
    let compiled = fixture
        .try_definition(expr(), &[rule.as_str()])
        .expect("a 4096-token matcher is accepted");
    assert_eq!(compiled.definition.rules.len(), 1);
}

#[test]
fn a_larger_matcher_is_rejected() {
    let fixture = Fixture::new();
    let matcher = "1 ".repeat(Limits::LANGUAGE.matcher_tokens + 1);
    let rule = format!("({matcher}) => 1");
    let errors = fixture
        .try_definition(expr(), &[rule.as_str()])
        .expect_err("a 4097-token matcher is rejected");
    assert!(errors.iter().any(|error| error.code().code() == "E2225"));
}

#[test]
fn emitted_token_budget_is_reported_with_a_trace() {
    let fixture = Fixture::new();
    let limits = Limits {
        emitted_tokens: 2,
        ..Limits::LANGUAGE
    };
    let definition = fixture.definition_with(expr(), &["() => [ 1 , 2 ]"], limits);
    let error = fixture.call_with(&definition, "", limits, None).err();
    assert_eq!(error.code().code(), "E2225");
    assert!(!error.message().is_empty());
}

#[test]
fn matcher_step_budget_terminates_a_pathological_pattern() {
    let fixture = Fixture::new();
    let limits = Limits {
        matcher_steps: 8,
        ..Limits::LANGUAGE
    };
    let definition =
        fixture.definition_with(expr(), &["($( $e:expr ),* , $t:expr) => [ $t ]"], limits);
    let error = fixture
        .call_with(&definition, "a , b , c , d , e", limits, None)
        .err();
    assert_eq!(error.code().code(), "E2225");
}

#[test]
fn expansion_depth_is_reported_for_a_budget_that_is_already_full() {
    let fixture = Fixture::new();
    let definition = fixture.definition(expr(), &["() => 1"]);
    let mut expander = crate::Expander::new(&fixture.interner);
    let mut budget = crate::Budget::new(crate::Limits::LANGUAGE);
    for _ in 0..Limits::LANGUAGE.expansion_depth {
        budget.enter().expect("depth is available");
    }
    let error = expander
        .expand(
            &definition,
            &[],
            seal_symbol::SyntaxContextId::ROOT,
            seal_span::Span::default(),
            None,
            &mut budget,
        )
        .expect_err("depth is exhausted");
    assert_eq!(error.code().code(), "E2224");
}
