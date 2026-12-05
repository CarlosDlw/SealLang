//! Diagnostic operations.
//!
//! A diagnostic is the one place a macro speaks to the author, so the tests pin
//! the parts it carries, the order they were added in, what a missing span means,
//! and that a handle is valid only for the invocation that created it.

use crate::diagnostic::{Applicability, Severity};
use crate::error::HostError;
use crate::tests::support::{Fixture, call, integer, lex, word};
use crate::value::HostValue;

/// Creates a diagnostic with the call's span and the given severity tag.
fn diagnostic(kernel: &mut crate::kernel::Kernel<'_>, severity: u64, message: &str) -> u64 {
    word(
        kernel,
        "diag.new",
        &[
            HostValue::Usize(severity),
            HostValue::Usize(0),
            HostValue::Text(message.to_owned()),
        ],
    )
}

#[test]
fn a_failure_carries_one_diagnostic() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(
        &mut kernel,
        Severity::Error.tag(),
        "`pair!` needs two names",
    );
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    assert_eq!(state.severity, Severity::Error);
    assert_eq!(state.message, "`pair!` needs two names");
    assert_eq!(state.labels.len(), 1, "a diagnostic always has one label");
    assert!(state.labels[0].primary);
    assert_eq!(
        state.labels[0].span, None,
        "the call span is the compiler's to fill in"
    );
    assert!(state.notes.is_empty());
    assert!(state.helps.is_empty());
    assert!(state.suggestion.is_none());
}

#[test]
fn labels_keep_their_spans_and_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Warning.tag(), "two names are equal");
    // Two real spans, so the test proves each label kept the one it was given.
    let words = crate::tests::support::tokens(&mut kernel, "a b");
    let first = word(&mut kernel, "token.span", &[HostValue::Usize(words[0])]);
    let second = word(&mut kernel, "token.span", &[HostValue::Usize(words[1])]);
    call(
        &mut kernel,
        "diag.label",
        &[
            HostValue::Usize(handle),
            HostValue::Usize(first),
            HostValue::Text("this name".to_owned()),
            HostValue::Bool(true),
        ],
    )
    .expect("a label is added");
    call(
        &mut kernel,
        "diag.label",
        &[
            HostValue::Usize(handle),
            HostValue::Usize(second),
            HostValue::Text("and this one".to_owned()),
            HostValue::Bool(false),
        ],
    )
    .expect("a secondary label is added");
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    assert_eq!(state.labels.len(), 3);
    assert!(state.labels[1].primary);
    assert_eq!(state.labels[1].message, "this name");
    assert!(!state.labels[2].primary);
    assert_eq!(state.labels[2].message, "and this one");
    assert_ne!(
        state.labels[1].span, state.labels[2].span,
        "each label kept its own span"
    );
}

#[test]
fn a_span_of_zero_is_the_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "no location");
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    assert_eq!(state.labels[0].span, None);
    // A real span is kept as it was given.
    let span = kernel.push_span(seal_span::Span::default());
    call(
        &mut kernel,
        "diag.label",
        &[
            HostValue::Usize(handle),
            span.clone(),
            HostValue::Text("here".to_owned()),
            HostValue::Bool(true),
        ],
    )
    .expect("a label is added");
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    assert_eq!(state.labels[1].span, Some(seal_span::Span::default()));
}

#[test]
fn a_note_and_a_help_are_kept_in_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "bad input");
    call(
        &mut kernel,
        "diag.note",
        &[
            HostValue::Usize(handle),
            HostValue::Text("first".to_owned()),
        ],
    )
    .expect("a note is added");
    call(
        &mut kernel,
        "diag.note",
        &[
            HostValue::Usize(handle),
            HostValue::Text("second".to_owned()),
        ],
    )
    .expect("a note is added");
    call(
        &mut kernel,
        "diag.help",
        &[
            HostValue::Usize(handle),
            HostValue::Text("fix it".to_owned()),
        ],
    )
    .expect("a help is added");
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    assert_eq!(state.notes, ["first", "second"]);
    assert_eq!(state.helps, ["fix it"]);
}

#[test]
fn a_suggestion_keeps_its_replacement_and_applicability() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "a name is missing");
    let span = kernel.push_span(seal_span::Span::default());
    call(
        &mut kernel,
        "diag.suggest",
        &[
            HostValue::Usize(handle),
            span.clone(),
            HostValue::Text("Value".to_owned()),
            HostValue::Usize(Applicability::MaybeIncorrect.tag()),
        ],
    )
    .expect("a suggestion is added");
    let state = kernel
        .diagnostic(&HostValue::Usize(handle))
        .expect("the diagnostic is live");
    let suggestion = state.suggestion.expect("the suggestion is kept");
    assert_eq!(suggestion.replacement, "Value");
    assert_eq!(suggestion.applicability, Applicability::MaybeIncorrect);
    assert_eq!(suggestion.span, Some(seal_span::Span::default()));
}

#[test]
fn a_second_suggestion_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "a name is missing");
    let args = [
        HostValue::Usize(handle),
        HostValue::Usize(0),
        HostValue::Text("Value".to_owned()),
        HostValue::Usize(Applicability::MachineApplicable.tag()),
    ];
    call(&mut kernel, "diag.suggest", &args).expect("the first suggestion is kept");
    let error =
        call(&mut kernel, "diag.suggest", &args).expect_err("a diagnostic carries one suggestion");
    assert!(
        matches!(
            error,
            HostError::Invalid {
                op: "diag.suggest",
                ..
            }
        ),
        "a refused suggestion is an invalid argument, not a stale handle"
    );
}

#[test]
fn an_unknown_severity_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(
        &mut kernel,
        "diag.new",
        &[
            HostValue::Usize(9),
            HostValue::Usize(0),
            HostValue::Text("nope".to_owned()),
        ],
    )
    .expect_err("a severity the boundary does not know");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn an_unknown_applicability_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "message");
    let error = call(
        &mut kernel,
        "diag.suggest",
        &[
            HostValue::Usize(handle),
            HostValue::Usize(0),
            HostValue::Text("Value".to_owned()),
            HostValue::Usize(7),
        ],
    )
    .expect_err("an applicability the boundary does not know");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn emitting_the_same_diagnostic_twice_records_it_once() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Warning.tag(), "unused name");
    let count = integer(&mut kernel, "diag.emit", &[HostValue::Usize(handle)]);
    assert_eq!(count, 1);
    let count = integer(&mut kernel, "diag.emit", &[HostValue::Usize(handle)]);
    assert_eq!(count, 1, "the same handle is reported once");
    let emitted = kernel.emitted_diagnostics();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].message, "unused name");
}

#[test]
fn emitted_diagnostics_keep_their_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = diagnostic(&mut kernel, Severity::Warning.tag(), "first");
    let second = diagnostic(&mut kernel, Severity::Warning.tag(), "second");
    call(&mut kernel, "diag.emit", &[HostValue::Usize(second)]).expect("the second is emitted");
    call(&mut kernel, "diag.emit", &[HostValue::Usize(first)]).expect("the first is emitted");
    let emitted = kernel.emitted_diagnostics();
    assert_eq!(
        emitted
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>(),
        ["second", "first"],
        "emission order is the macro's order"
    );
}

#[test]
fn a_handle_from_a_finished_invocation_is_stale() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "message");
    kernel.finish();
    assert!(
        kernel.diagnostic(&HostValue::Usize(handle)).is_none(),
        "a finished invocation keeps no diagnostic"
    );
    let error = call(
        &mut kernel,
        "diag.note",
        &[HostValue::Usize(handle), HostValue::Text("late".to_owned())],
    )
    .expect_err("the table was cleared");
    assert!(matches!(error, HostError::Stale { .. }));
}

#[test]
fn a_handle_of_another_kind_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    let error = call(
        &mut kernel,
        "diag.note",
        &[HostValue::Usize(stream), HostValue::Text("text".to_owned())],
    )
    .expect_err("a stream is not a diagnostic");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_suggestion_span_must_be_a_span() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let handle = diagnostic(&mut kernel, Severity::Error.tag(), "message");
    let stream = lex(&mut kernel, "a");
    let error = call(
        &mut kernel,
        "diag.suggest",
        &[
            HostValue::Usize(handle),
            HostValue::Usize(stream),
            HostValue::Text("b".to_owned()),
            HostValue::Usize(Applicability::MachineApplicable.tag()),
        ],
    )
    .expect_err("a stream is not a span");
    assert!(matches!(error, HostError::Invalid { .. }));
}
