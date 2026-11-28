//! Definition diagnostics of the macro surface.
//!
//! A definition error is reported before any call exists, so it carries no
//! expansion trace. These tests pin the parts a user needs: the code, the primary
//! span, the secondary span when the error relates two places, the help that
//! names the fix, and the notes that carry the surrounding context.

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
