//! Lints of the macro definition surface.
//!
//! A lint is a named policy on a warning, not an error: it points at a
//! definition the compiler accepted but whose written shape does not do what it
//! looks like. These tests pin the name, the message, the spans, the exemption
//! rules, and the guarantee that a lint changes nothing else.

use seal_diagnostics::{Diagnostic, Level, LintLevel};

use crate::tests::support::Fixture;

/// Returns the diagnostics carrying `lint`.
fn lints(fixture: &Fixture, lint: &'static str) -> Vec<Diagnostic> {
    fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.lint() == Some(lint))
        .collect()
}

/// Returns the messages of the diagnostics carrying `lint`.
fn messages(fixture: &Fixture, lint: &'static str) -> Vec<String> {
    lints(fixture, lint)
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect()
}

#[test]
fn an_unused_capture_is_a_warning() {
    let fixture =
        Fixture::new("macro make -> expr { ($value:expr) => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    let lints = lints(&fixture, "unused_macro_capture");
    assert_eq!(lints.len(), 1, "one capture, one warning");
    assert_eq!(
        lints[0].level(),
        Level::Warning,
        "a lint is a warning by default"
    );
    assert!(
        lints[0]
            .message()
            .contains("the capture `$value` is never used"),
        "the message names the capture: {}",
        lints[0].message()
    );
    assert_eq!(lints[0].labels().len(), 1, "the warning points at one span");
    assert!(
        lints[0].labels()[0].message.contains("never used"),
        "the label states the problem: {:?}",
        lints[0].labels()[0].message
    );
}

#[test]
fn an_underscore_capture_is_not_unused() {
    let fixture =
        Fixture::new("macro make -> expr { ($_value:expr) => 1 }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    assert!(
        lints(&fixture, "unused_macro_capture").is_empty(),
        "a leading underscore states the discard: {:?}",
        messages(&fixture, "unused_macro_capture")
    );
}

#[test]
fn a_capture_used_only_in_a_repetition_is_used() {
    let fixture = Fixture::new(
        "macro list -> expr { ($($item:expr),*) => [ $( $item ),* ] }\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        lints(&fixture, "unused_macro_capture").is_empty(),
        "a hole inside a repetition uses the capture: {:?}",
        messages(&fixture, "unused_macro_capture")
    );
}

#[test]
fn an_unreachable_rule_is_a_warning() {
    let fixture = Fixture::new(
        "macro make -> expr { ($($token:tt)*) => 0; (a) => 1; }\nfunc main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let lints = lints(&fixture, "unreachable_macro_rule");
    assert_eq!(lints.len(), 1, "one shadowed rule, one warning");
    assert_eq!(lints[0].level(), Level::Warning, "the lint is a warning");
    assert!(
        lints[0]
            .message()
            .contains("rule 2 can never match: rule 1 already accepts"),
        "the message names both rules by position: {}",
        lints[0].message()
    );
}

#[test]
fn a_rule_after_a_catch_all_is_unreachable() {
    let fixture = Fixture::new(
        "macro make -> expr { ($($rest:tt)*) => 0; (a b c) => 1; }\nfunc main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert_eq!(
        messages(&fixture, "unreachable_macro_rule"),
        [
            "unreachable_macro_rule: rule 2 can never match: rule 1 already accepts every input it can"
        ],
        "a catch-all accepts whatever the later rule spells"
    );
}

#[test]
fn a_disjoint_later_rule_is_not_unreachable() {
    let fixture =
        Fixture::new("macro make -> expr { (a) => 0; (b) => 1; }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    assert!(
        lints(&fixture, "unreachable_macro_rule").is_empty(),
        "two rules that accept different tokens are both reachable"
    );
}

#[test]
fn a_repetition_rule_is_not_unreachable() {
    let fixture = Fixture::new(
        "macro make -> expr { (a) => 0; ($($token:tt)*) => 1; }\nfunc main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        lints(&fixture, "unreachable_macro_rule").is_empty(),
        "a repetition after a literal rule still accepts other input"
    );
}

#[test]
fn both_lints_can_be_denied() {
    let fixture = Fixture::new(
        "macro unused -> expr { ($value:expr) => 1 }\n\
         macro shadow -> expr { ($($_token:tt)*) => 0; (a) => 1; }\n\
         func main() -> i32 { 0 }",
    );
    fixture
        .dcx
        .set_lint_level(seal_diagnostics::UNUSED_MACRO_CAPTURE, LintLevel::Deny);
    fixture
        .dcx
        .set_lint_level(seal_diagnostics::UNREACHABLE_MACRO_RULE, LintLevel::Deny);
    let _ = fixture.lower();

    for lint in ["unused_macro_capture", "unreachable_macro_rule"] {
        let denied = lints(&fixture, lint);
        assert_eq!(denied.len(), 1, "{lint} fires once");
        assert_eq!(
            denied[0].level(),
            Level::Error,
            "a denied lint is an error: {lint}"
        );
        assert!(
            denied[0]
                .notes()
                .iter()
                .any(|note| note.contains(&format!("the lint `{lint}` is denied"))),
            "the note names the policy: {:?}",
            denied[0].notes()
        );
    }
}

#[test]
fn a_lint_does_not_change_expansion() {
    let unused = Fixture::new(
        "macro make -> expr { ($value:expr) => $value }\n\
         func main() -> i32 { make!(1) }",
    );
    let unused_hir = unused.lower();
    let used = Fixture::new(
        "macro make -> expr { ($value:expr) => 1 * $value }\n\
         func main() -> i32 { make!(1) }",
    );
    let used_hir = used.lower();

    assert!(
        unused
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.level() != Level::Error),
        "the lint does not make the call fail: {:?}",
        unused.diagnostics()
    );
    let records = unused_hir.expansions();
    assert_eq!(records.len(), 1, "the call still expanded exactly once");
    assert_eq!(records[0].rule_index, 0, "the matched rule is recorded");
    assert_eq!(
        used_hir.expansions().len(),
        records.len(),
        "the same call expands the same number of times either way"
    );
    assert_eq!(
        used_hir.expansions()[0].kind,
        records[0].kind,
        "the expansion kind is the same with or without a lint"
    );
}

#[test]
fn a_lint_is_not_emitted_for_a_poisoned_definition() {
    let fixture =
        Fixture::new("macro bad -> expr { ($unused:expr) => 1 + }\nfunc main() -> i32 { 0 }");
    let _ = fixture.lower();

    assert!(
        !fixture.codes().is_empty(),
        "the definition is rejected: {:?}",
        fixture.codes()
    );
    assert!(
        lints(&fixture, "unused_macro_capture").is_empty(),
        "a definition that does not compile has no lints: {:?}",
        messages(&fixture, "unused_macro_capture")
    );
}

#[test]
fn unused_capture_fires_once_per_capture() {
    let fixture = Fixture::new(
        "macro make -> expr { ($first:expr, $second:expr) => 0 }\nfunc main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let messages = messages(&fixture, "unused_macro_capture");
    assert_eq!(messages.len(), 2, "one warning per capture: {messages:?}");
    assert!(
        messages[0].contains("`$first`"),
        "the first capture is named: {}",
        messages[0]
    );
    assert!(
        messages[1].contains("`$second`"),
        "the second capture is named: {}",
        messages[1]
    );
}

#[test]
fn unreachable_rule_fires_once_per_rule() {
    let fixture = Fixture::new(
        "macro make -> expr { ($($token:tt)*) => 0; (a) => 1; (b) => 2; }\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let messages = messages(&fixture, "unreachable_macro_rule");
    assert_eq!(
        messages.len(),
        2,
        "one warning per shadowed rule: {messages:?}"
    );
    assert!(messages[0].contains("rule 2"), "{}", messages[0]);
    assert!(messages[1].contains("rule 3"), "{}", messages[1]);
}

#[test]
fn a_generated_macro_diagnostic_has_the_call_trace() {
    // A generated macro's rules cannot capture, so neither definition lint can
    // apply to one. The trace still has to reach a diagnostic about it: the
    // definition was written by the call, and the reader never typed it.
    let source = "macro gen -> item { () => { macro inner -> expr { () => 1; () => 2; } } }\n\
                  gen!();\n\
                  func main() -> i32 { 0 }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();

    let codes = fixture.codes();
    let reported = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some("E2210"))
        .unwrap_or_else(|| panic!("the generated definition is rejected: {codes:?}"));
    let expansion = reported
        .expansion()
        .expect("a generated definition names the call that wrote it");
    assert_eq!(expansion.rule, 0, "the generating rule is recorded");
    assert_eq!(
        &source[expansion.call_site.lo().to_usize()..expansion.call_site.hi().to_usize()],
        "gen!()",
        "the call site is the spelling the user wrote"
    );
    assert!(
        fixture
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.lint().is_none()),
        "a definition that does not compile carries no lints"
    );
}

#[test]
fn lint_output_is_deterministic() {
    let source = "macro make -> expr { ($($token:tt)*) => 0; (a) => 1; ($unused:expr) => 2; }\n\
                  func main() -> i32 { 0 }";
    let render = || {
        let fixture = Fixture::new(source);
        let _ = fixture.lower();
        fixture
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.lint().is_some())
            .map(|diagnostic| {
                (
                    diagnostic.lint(),
                    diagnostic.message().to_owned(),
                    diagnostic
                        .labels()
                        .iter()
                        .map(|label| (label.span.lo().to_usize(), label.span.hi().to_usize()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(render(), render(), "the same definition lints identically");
}
