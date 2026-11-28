//! Robustness: malformed input, pathological patterns, and hard budgets.

use seal_ast::{Delimiter, MacroKind, TokenTree};

use super::support::Fixture;
use crate::{Expander, Limits};

#[test]
fn no_engine_path_panics_on_truncated_groups() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let open = fixture.tokens("(")[0];
    let truncated = TokenTree::Group {
        delimiter: Delimiter::Paren,
        open,
        // A truncated group is one whose closer belongs to another delimiter.
        close: fixture.tokens("]")[0],
        tokens: Vec::new(),
    };
    let mut expander = Expander::new(&fixture.interner);
    let result = fixture.expand_raw(&mut expander, &definition, &[truncated], None, None);
    assert!(
        result.is_err(),
        "a group closed by the wrong delimiter is not an expression"
    );
    let empty = TokenTree::Group {
        delimiter: Delimiter::Paren,
        open,
        close: fixture.tokens(")")[0],
        tokens: Vec::new(),
    };
    let mut expander = Expander::new(&fixture.interner);
    assert!(
        fixture
            .expand_raw(&mut expander, &definition, &[empty], None, None)
            .is_ok(),
        "an empty group is the empty tuple and must not panic"
    );
}

#[test]
fn a_pathological_backtracking_rule_hits_the_step_budget() {
    let fixture = Fixture::new();
    let limits = Limits {
        matcher_steps: 4,
        ..Limits::LANGUAGE
    };
    let definition = fixture.definition_with(
        MacroKind::Expr,
        &["($( $e:expr ),* , $tail:expr) => [ $tail ]"],
        limits,
    );
    let error = fixture
        .call_with(&definition, "a , b , c , d , e , f", limits, None)
        .err();
    assert_eq!(error.code().code(), "E2225");
}

#[test]
fn a_million_emitted_tokens_hits_the_token_budget() {
    let fixture = Fixture::new();
    // Eight emitted tokens per element, under the language limit of one million
    // emitted tokens. The bound is the language mechanism, not a test limit.
    let elements = Limits::LANGUAGE.emitted_tokens / 8;
    let arguments = "a ".repeat(elements);
    let definition = fixture.definition(
        MacroKind::Expr,
        &["($( $e:tt )*) => { $( $e 1 1 1 1 1 1 1 )* }"],
    );
    let error = fixture.call(&definition, &arguments).err();
    assert_eq!(error.code().code(), "E2225");
    assert!(error.message().contains("emitted"));
}

#[test]
fn a_very_large_repetition_is_matched_iteratively() {
    let fixture = Fixture::new();
    let elements = 50_000;
    let arguments = "a ".repeat(elements);
    // The template does not splice the capture, so the test measures matching a
    // very long repetition without paying for a fifty-thousand-statement reparse.
    let definition = fixture.definition(MacroKind::Expr, &["($( $_:tt )*) => 1"]);
    let expansion = fixture.call(&definition, &arguments).ok();
    fixture.assert_spelling(&expansion.tokens, "1");
    let mut expander = Expander::new(&fixture.interner);
    fixture
        .expand_raw(&mut expander, &definition, &fixture.trees("a"), None, None)
        .expect("a small input still expands");
}
