//! Expansion records.

use seal_ast::MacroKind;

use super::support::Fixture;
use crate::{Expander, Input, argument_fingerprint};

#[test]
fn a_trace_records_rule_and_parent() {
    let fixture = Fixture::new();
    let inner = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let outer = fixture.definition(MacroKind::Expr, &["() => [ 1 ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let parent = fixture
        .expand_in(&mut expander, &outer, "", None, None)
        .expect("outer expansion");
    let child = fixture
        .expand_in(&mut expander, &inner, "a", None, Some(parent.trace))
        .expect("inner expansion");
    let record = expander.traces().get(child.trace).expect("recorded");
    assert_eq!(record.parent, Some(parent.trace));
    assert_eq!(record.rule_index, 0);
    assert_eq!(record.macro_name, inner.name);
    assert_eq!(record.mark, child.mark);
    assert_eq!(record.ctx, child.ctx);
    assert_eq!(expander.traces().len(), 2);
}

#[test]
fn a_trace_records_each_capture_extent() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($a:expr , $b:expr) => [ $a ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "one , two", None, None)
        .expect("expansion");
    let record = expander.traces().get(expansion.trace).expect("recorded");
    assert_eq!(record.captures.len(), 2);
    assert!(fixture.spells(&record.captures[0].tokens, "one"));
    assert!(fixture.spells(&record.captures[1].tokens, "two"));
    assert_eq!(record.captures[0].tokens, expansion.captures[0].tokens);
}

#[test]
fn trace_ids_are_deterministic() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut first = Expander::new(&fixture.interner);
    let mut second = Expander::new(&fixture.interner);
    let a = fixture
        .expand_in(&mut first, &definition, "a", None, None)
        .expect("expansion");
    let b = fixture
        .expand_in(&mut second, &definition, "a", None, None)
        .expect("expansion");
    assert_eq!(a.trace, b.trace);
    assert_eq!(first.traces().records(), second.traces().records());
}

#[test]
fn argument_fingerprint_ignores_spans() {
    let fixture = Fixture::new();
    let compact = Input::new(fixture.tokens("a + b"));
    let spaced = Input::new(fixture.tokens("a  +            b"));
    assert_eq!(
        argument_fingerprint(&compact),
        argument_fingerprint(&spaced),
        "the fingerprint depends on tokens, never on positions"
    );
    let different = Input::new(fixture.tokens("a - b"));
    assert_ne!(
        argument_fingerprint(&compact),
        argument_fingerprint(&different)
    );
}
