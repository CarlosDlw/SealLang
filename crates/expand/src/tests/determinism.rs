//! Determinism: identical inputs produce identical tokens, traces, and matches.

use seal_ast::MacroKind;

use super::support::Fixture;
use crate::{Budget, Expander, Limits};

#[test]
fn the_same_definition_and_arguments_produce_identical_tokens() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($( $e:expr ),*) => [ $( $e ),* ]"]);
    let mut first = Expander::new(&fixture.interner);
    let mut second = Expander::new(&fixture.interner);
    let a = fixture
        .expand_in(&mut first, &definition, "a , b + c , d", None, None)
        .expect("first expansion");
    let b = fixture
        .expand_in(&mut second, &definition, "a , b + c , d", None, None)
        .expect("second expansion");
    assert_eq!(a.tokens, b.tokens);
    assert_eq!(a.mark, b.mark);
    assert_eq!(a.ctx, b.ctx);
}

#[test]
fn the_same_input_produces_identical_traces() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($a:expr , $b:expr) => [ $a ]"]);
    let mut first = Expander::new(&fixture.interner);
    let mut second = Expander::new(&fixture.interner);
    fixture
        .expand_in(&mut first, &definition, "one , two", None, None)
        .expect("first expansion");
    fixture
        .expand_in(&mut second, &definition, "one , two", None, None)
        .expect("second expansion");
    assert_eq!(first.traces().records(), second.traces().records());
}

#[test]
fn rule_order_never_depends_on_a_hash_map() {
    let fixture = Fixture::new();
    let definition = fixture.definition(
        MacroKind::Expr,
        &[
            "($( $t:tt )*) => 1",
            "($a:expr , $b:expr) => 2",
            "($e:expr) => 3",
        ],
    );
    let fingerprints: Vec<u128> = definition
        .rules
        .iter()
        .map(|rule| rule.fingerprint.as_u128())
        .collect();
    let recompiled = fixture.definition(
        MacroKind::Expr,
        &[
            "($( $t:tt )*) => 1",
            "($a:expr , $b:expr) => 2",
            "($e:expr) => 3",
        ],
    );
    let again: Vec<u128> = recompiled
        .rules
        .iter()
        .map(|rule| rule.fingerprint.as_u128())
        .collect();
    assert_eq!(fingerprints, again);
    let mut expander = Expander::new(&fixture.interner);
    let mut expansion: Option<crate::Expansion> = None;
    for _ in 0..5 {
        let next = fixture
            .expand_in(&mut expander, &definition, "a , b", None, None)
            .expect("the second rule matches");
        if let Some(previous) = &expansion {
            assert_eq!(
                fixture.spellings(&previous.tokens),
                fixture.spellings(&next.tokens)
            );
        }
        expansion = Some(next);
    }
    fixture.assert_spelling(&expansion.expect("expansion").tokens, "1");
}

#[test]
fn a_failed_rule_does_not_leave_state_behind() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($a:expr , $b:expr) => ( $a , $b )"]);
    let mut expander = Expander::new(&fixture.interner);
    assert!(
        fixture
            .expand_in(&mut expander, &definition, "one", None, None)
            .is_err()
    );
    let after = fixture
        .expand_in(&mut expander, &definition, "one , two", None, None)
        .expect("the rule matches after a failure");
    assert_eq!(after.captures.len(), 2);
    assert!(fixture.spells(&after.captures[0].tokens, "one"));
    assert!(fixture.spells(&after.captures[1].tokens, "two"));
}

#[test]
fn a_successful_rule_resets_the_budget_owner() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let mut budget = Budget::new(Limits::LANGUAGE);
    expander
        .expand(
            &definition,
            &fixture.trees("value"),
            seal_symbol::SyntaxContextId::ROOT,
            seal_span::Span::default(),
            None,
            &mut budget,
        )
        .expect("expansion");
    assert_eq!(budget.depth(), 0, "the expansion leaves no depth behind");
    assert!(budget.steps() > 0);
    assert!(budget.tokens() > 0);
    let mut second = Expander::new(&fixture.interner);
    fixture
        .expand_in(&mut second, &definition, "value", None, None)
        .expect("a second engine expands the same way");
}
