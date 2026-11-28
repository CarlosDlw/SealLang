//! Definition and call diagnostics of the macro surface.
//!
//! A definition error is reported before any call exists, so it carries no
//! expansion trace. A call error is reported at the call site and relates the
//! call to the definition it could not use. These tests pin the parts a user
//! needs: the code, the primary span, the secondary labels when the error relates
//! two places, the help that names the fix, and the notes that carry the
//! surrounding context.

use seal_diagnostics::{Diagnostic, LabelStyle};

use crate::tests::support::Fixture;

/// Returns the first diagnostic with `code`.
///
/// A malformed definition can report the same code more than once, because the
/// parser recovers rule by rule; each of those reports carries the same parts, so
/// the first one is the subject of the row.
fn diagnostic(fixture: &Fixture, code: &str) -> Diagnostic {
    let mut matches: Vec<Diagnostic> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some(code))
        .collect();
    assert!(
        !matches.is_empty(),
        "expected at least one {code}, got {:?}",
        fixture.codes()
    );
    matches.remove(0)
}

/// Returns the label styles of `diagnostic`, in order.
fn styles(diagnostic: &Diagnostic) -> Vec<LabelStyle> {
    diagnostic
        .labels()
        .iter()
        .map(|label| label.style)
        .collect()
}

/// Asserts that the diagnostic carries a help containing `fragment`.
fn assert_help(diagnostic: &Diagnostic, fragment: &str) {
    assert!(
        diagnostic
            .helps()
            .iter()
            .any(|help| help.contains(fragment)),
        "expected a help containing {fragment:?}, got {:?}",
        diagnostic.helps()
    );
}

#[test]
fn e2200_points_at_the_missing_arrow() {
    let fixture = Fixture::new("macro make -> expr { () 1; }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2200");
    assert!(
        error.message().contains("needs `=>`"),
        "message names the missing arrow: {}",
        error.message()
    );
    assert_eq!(styles(&error), [LabelStyle::Primary]);
    assert_help(&error, "=> template");
}

#[test]
fn e2201_lists_the_five_kinds() {
    let fixture = Fixture::new("macro make -> value { () => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2201");
    assert!(
        error
            .message()
            .contains("`value` is not a macro output kind"),
        "message quotes the rejected spelling: {}",
        error.message()
    );
    let help = error.helps().first().cloned().unwrap_or_default();
    for kind in ["`expr`", "`ty`", "`pat`", "`stmt`", "`item`"] {
        assert!(help.contains(kind), "the help lists {kind}: {help}");
    }
}

#[test]
fn e2202_shows_the_two_adjacent_captures() {
    let fixture =
        Fixture::new("macro make -> expr { ($a:expr $b:expr) => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2202");
    assert!(
        error.message().contains("`expr` capture has no boundary"),
        "message names the capture kind: {}",
        error.message()
    );
    assert_eq!(styles(&error), [LabelStyle::Primary]);
    assert_help(&error, "single-token");
}

#[test]
fn e2203_shows_the_bad_repetition() {
    let fixture =
        Fixture::new("macro make -> expr { ($($x:expr),?) => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2203");
    assert!(
        error.message().contains("`?` repeats zero or one element"),
        "message names the operator and the problem: {}",
        error.message()
    );
    assert_help(&error, "separator");
}

#[test]
fn e2204_shows_both_capture_spans() {
    let fixture =
        Fixture::new("macro make -> expr { ($x:expr, $x:expr) => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2204");
    assert!(
        error.message().contains("`x` is bound twice"),
        "message names the capture: {}",
        error.message()
    );
    assert_eq!(
        styles(&error),
        [LabelStyle::Primary, LabelStyle::Secondary],
        "the second binding is primary and the first is secondary"
    );
    assert_eq!(error.labels()[1].message, "first bound here");
    assert_help(&error, "rename one of the two");
}

#[test]
fn e2205_shows_the_depth_chain() {
    let fixture =
        Fixture::new("macro make -> expr { ($($x:expr),*) => $x }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2205");
    assert!(
        error
            .message()
            .contains("`x` is captured at repetition depth 1 and used at depth 0"),
        "message shows both depths: {}",
        error.message()
    );
    assert_help(&error, "same repetition");
}

#[test]
fn e2206_shows_the_template_span() {
    let fixture = Fixture::new("macro make -> ty { () => 1 + }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2206");
    assert_eq!(styles(&error), [LabelStyle::Primary]);
    assert!(
        !error.message().is_empty(),
        "the parser's message is kept as the reason"
    );
    assert_help(&error, "declare the kind");
}

#[test]
fn e2207_shows_the_hole_and_the_expected_position() {
    let fixture =
        Fixture::new("macro make -> ty { ($value:expr) => $value }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2207");
    assert!(
        error
            .message()
            .contains("a `expr` hole cannot stand in a `ty` template"),
        "message names the hole kind and the template: {}",
        error.message()
    );
    assert_help(&error, "kind this position expects");
}

#[test]
fn e2208_names_the_unknown_capture() {
    let fixture =
        Fixture::new("macro make -> expr { ($value:expr) => $missing }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2208");
    assert!(
        error.message().contains("`missing`"),
        "message names the unknown capture: {}",
        error.message()
    );
    assert!(
        error.notes().iter().any(|note| note.contains("`value`")),
        "the note lists what the rule does bind: {:?}",
        error.notes()
    );
    assert_help(&error, "add the capture to the matcher");
}

#[test]
fn e2209_shows_the_identifier_result() {
    let fixture = Fixture::new(
        "macro make -> item { () => { func `struct`() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2209");
    assert!(
        error.message().contains("`struct` is a keyword"),
        "message shows the rendered result: {}",
        error.message()
    );
    assert_help(&error, "`$name:ident`");
}

#[test]
fn e2210_shows_both_rule_spans() {
    let fixture = Fixture::new(
        "macro make -> expr { ($a:expr) => 1; ($b:expr) => 2; }\nfunc main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2210");
    assert_eq!(
        styles(&error),
        [LabelStyle::Primary, LabelStyle::Secondary],
        "the later rule is primary and the earlier one is secondary"
    );
    assert_eq!(error.labels()[1].message, "first rule with this matcher");
    assert_help(&error, "remove the duplicate");
}

#[test]
fn e2220_lists_in_scope_macros() {
    let fixture = Fixture::new(
        "macro helper -> expr { () => 1 }\n\
         func main() -> i32 { helperr!() }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2220");
    assert!(
        error.message().contains("unknown macro `helperr`"),
        "message spells the path as written: {}",
        error.message()
    );
    assert!(
        error
            .notes()
            .iter()
            .any(|note| note.contains("the macros in scope here are `helper`")),
        "the note lists what the call could have named: {:?}",
        error.notes()
    );
}

#[test]
fn e2221_names_the_declared_and_used_position() {
    let fixture = Fixture::new(
        "macro flag -> expr { () => 1 }\n\
         func main() -> flag!() { 0 }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2221");
    assert!(
        error.message().contains("a `expr` macro") && error.message().contains("a type"),
        "message names both the declared kind and the used position: {}",
        error.message()
    );
    assert_help(&error, "declare it with `-> ty`");
}

#[test]
fn e2222_lists_three_best_attempts() {
    let fixture = Fixture::new(
        "macro mix -> expr {\n\
             (a b c) => 0;\n\
             (a b) => 1;\n\
             (a b 1) => 2;\n\
             ($e:ident) => 3;\n\
         }\n\
         func main() -> i32 { mix!(a b + c) }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2222");
    assert!(
        error
            .message()
            .contains("no rule of this macro matches the call"),
        "message states the summary: {}",
        error.message()
    );
    assert_eq!(
        error.labels().len(),
        4,
        "the call site plus at most three attempts: {:?}",
        error.labels()
    );
    assert_help(&error, "add a rule that accepts these arguments");
}

#[test]
fn e2222_orders_attempts_by_progress() {
    let fixture = Fixture::new(
        "macro mix -> expr {\n\
             (a b c) => 0;\n\
             (a b) => 1;\n\
             (a b 1) => 2;\n\
             ($e:ident) => 3;\n\
         }\n\
         func main() -> i32 { mix!(a b + c) }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2222");
    let attempts: Vec<&str> = error.labels()[1..]
        .iter()
        .map(|label| label.message.as_str())
        .collect();
    assert_eq!(
        attempts,
        [
            "rule 1 expected `c` after 2 argument token(s)",
            "rule 2 expected the end of the arguments after 2 argument token(s)",
            "rule 3 expected a number after 2 argument token(s)",
        ],
        "attempts are ordered by how far they got, best first: {attempts:?}"
    );
}

#[test]
fn e2222_notes_the_farthest_token() {
    let fixture = Fixture::new(
        "macro mix -> expr {\n\
             (a b c) => 0;\n\
             (a b 1) => 2;\n\
         }\n\
         func main() -> i32 { mix!(a b + c) }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2222");
    assert!(
        error
            .notes()
            .iter()
            .any(|note| note.contains("the arguments hold `+` there")),
        "the note names the token the arguments held: {:?}",
        error.notes()
    );
}

#[test]
fn e2223_shows_the_hole_span_and_the_reparse_error() {
    let fixture = Fixture::new(
        "macro bad -> ty { ($($value:tt)*) => { $($value)* } }\n\
         func main() -> bad!(1 1) { 0 }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2223");
    assert_eq!(
        styles(&error),
        [LabelStyle::Primary],
        "one hole is at fault"
    );
    assert!(
        error.message().contains("do not parse in this position"),
        "message names the splice: {}",
        error.message()
    );
    assert!(
        error.message().len()
            > "the tokens spliced from a `tt` capture do not parse in this position: ".len(),
        "the parser's reason is kept: {}",
        error.message()
    );
    assert_help(&error, "splice tokens the position can accept");
}

#[test]
fn e2224_shows_the_call_chain() {
    let fixture = Fixture::new(
        "macro count -> expr { ($($token:tt)*) => { count!($($token)* x) } }\n\
         func main() -> i32 { count!() }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2224");
    assert!(
        error.message().contains("nested more than 128 levels deep"),
        "message prints the limit: {}",
        error.message()
    );
    assert!(
        error
            .notes()
            .iter()
            .any(|note| note.contains("the expansion chain is `count` x")),
        "the note prints the chain, with the recursion collapsed: {:?}",
        error.notes()
    );
}

#[test]
fn e2225_names_the_exhausted_budget() {
    let fixture = Fixture::new(
        "macro grow -> expr { ($($token:tt)*) => { grow!($($token)* $($token)*) } }\n\
         func main() -> i32 { grow!(a) }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2225");
    assert!(
        error
            .message()
            .contains("exceeded the emitted tokens limit of 1000000"),
        "message names the limit and its value: {}",
        error.message()
    );
    assert_help(&error, "split the macro");
}

#[test]
fn e2226_prints_the_cycle_in_order() {
    let fixture = Fixture::new(
        "macro first -> expr { ($($token:tt)*) => { second!($($token)*) } }\n\
         macro second -> expr { ($($token:tt)*) => { first!($($token)*) } }\n\
         func main() -> i32 { first!() }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2226");
    let message = error.message();
    let first = message.find("first").expect("the cycle names `first`");
    let second = message.find("second").expect("the cycle names `second`");
    assert!(
        first < second,
        "the cycle is printed in call order: {message}"
    );
    assert_help(&error, "make the recursive call use different arguments");
}

#[test]
fn e2228_names_both_captures_and_counts() {
    let fixture = Fixture::new(
        "macro zip -> expr { ($($a:expr),* ; $($b:expr),*) => [ $( ($a, $b) ),* ] }\n\
         func main() -> i32 { zip!(1 ; 2, 3) }",
    );
    let _ = fixture.lower();

    let error = diagnostic(&fixture, "E2228");
    assert!(
        error
            .message()
            .contains("`a` repeats 1 time but `b` repeats 2 times"),
        "message names both captures and both counts: {}",
        error.message()
    );
    let labels = error.labels();
    assert_eq!(
        styles(&error),
        [
            LabelStyle::Primary,
            LabelStyle::Secondary,
            LabelStyle::Secondary
        ]
    );
    assert_eq!(labels[1].message, "`a` supplies 1 element here");
    assert_eq!(labels[2].message, "`b` supplies 2 elements here");
    assert_help(&error, "make both captures repeat the same number of times");
}
