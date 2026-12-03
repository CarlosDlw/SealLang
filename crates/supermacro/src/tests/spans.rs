//! Span operations: position, extent, and the text a span covers.
//!
//! `token.lex` registers its text as its own file, so the spans of the tokens it
//! produces name the text that was lexed. A test that needs a span of its own
//! registers a file and pushes the span, which is exactly what the compiler does
//! when it hands a macro the invocation's span.

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::tests::support::{Fixture, boolean, call, integer, text, tokens, word};
use crate::value::HostValue;
use seal_span::FileName;

/// Returns a kernel that may read source text.
fn reader(fixture: &Fixture) -> crate::kernel::Kernel<'_> {
    let mut grants = Grants::always();
    grants.insert(Capability::Source);
    fixture.kernel_with(grants)
}

#[test]
fn line_and_column_are_one_based() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let source = "a + b\n  c";
    let tokens = tokens(&mut kernel, source);
    let first = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    assert_eq!(
        integer(&mut kernel, "span.line", &[HostValue::Usize(first)]),
        1
    );
    assert_eq!(
        integer(&mut kernel, "span.column", &[HostValue::Usize(first)]),
        1
    );
    let last = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[3])]);
    assert_eq!(
        integer(&mut kernel, "span.line", &[HostValue::Usize(last)]),
        2,
        "`c` is on the second line"
    );
    assert_eq!(
        integer(&mut kernel, "span.column", &[HostValue::Usize(last)]),
        3,
        "`c` starts the third column of its line"
    );
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(first)]),
        0
    );
    assert_eq!(
        integer(&mut kernel, "span.end", &[HostValue::Usize(first)]),
        1
    );
    assert_eq!(
        integer(&mut kernel, "span.end", &[HostValue::Usize(last)]),
        source.len() as u64
    );
}

#[test]
fn span_text_reads_the_source_it_covers() {
    let fixture = Fixture::new();
    let mut kernel = reader(&fixture);
    let tokens = tokens(&mut kernel, "a + b");
    let plus = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[1])]);
    assert_eq!(
        text(&mut kernel, "span.text", &[HostValue::Usize(plus)]),
        "+"
    );
}

#[test]
fn a_join_of_two_files_is_rejected() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let left = tokens(&mut kernel, "a");
    let right = tokens(&mut kernel, "b");
    let left = word(&mut kernel, "token.span", &[HostValue::Usize(left[0])]);
    let right = word(&mut kernel, "token.span", &[HostValue::Usize(right[0])]);
    // Two lexed texts are two files: a join would have to claim bytes in a file
    // the span does not belong to.
    let error = call(
        &mut kernel,
        "span.join",
        &[HostValue::Usize(left), HostValue::Usize(right)],
    )
    .expect_err("two files have no span between them");
    assert_eq!(
        error,
        HostError::Invalid {
            op: "span.join",
            detail: "two spans in different files"
        }
    );
    assert_eq!(error.code().code(), "E2328");
}

#[test]
fn a_join_of_two_spans_in_one_file_covers_both() {
    let fixture = Fixture::new();
    let mut kernel = reader(&fixture);
    let tokens = tokens(&mut kernel, "a + b");
    let first = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    let last = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[2])]);
    let joined = word(
        &mut kernel,
        "span.join",
        &[HostValue::Usize(first), HostValue::Usize(last)],
    );
    assert_eq!(
        text(&mut kernel, "span.text", &[HostValue::Usize(joined)]),
        "a + b"
    );
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(joined)]),
        0
    );
    assert_eq!(
        integer(&mut kernel, "span.end", &[HostValue::Usize(joined)]),
        5
    );
    assert_eq!(
        integer(&mut kernel, "span.file", &[HostValue::Usize(joined)]),
        integer(&mut kernel, "span.file", &[HostValue::Usize(first)])
    );
    assert!(!boolean(
        &mut kernel,
        "span.is_empty",
        &[HostValue::Usize(joined)]
    ));
}

#[test]
fn an_empty_span_keeps_its_position() {
    let fixture = Fixture::new();
    let file = fixture
        .source_map
        .add_file(FileName::virtual_name("<empty-span>"), "abc".to_owned())
        .expect("a registerable file");
    let at = fixture
        .source_map
        .span(file, 1..1)
        .expect("a span inside the file");
    assert!(at.is_empty());
    let mut kernel = reader(&fixture);
    let empty = match kernel.push_span(at) {
        HostValue::Usize(word) => word,
        other => panic!("`push_span` did not produce a handle: {other:?}"),
    };
    assert!(boolean(
        &mut kernel,
        "span.is_empty",
        &[HostValue::Usize(empty)]
    ));
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(empty)]),
        1,
        "an empty span is a position, not a missing span"
    );
    assert_eq!(
        integer(&mut kernel, "span.end", &[HostValue::Usize(empty)]),
        1
    );
    assert_eq!(
        integer(&mut kernel, "span.line", &[HostValue::Usize(empty)]),
        1
    );
    assert_eq!(
        integer(&mut kernel, "span.column", &[HostValue::Usize(empty)]),
        2
    );
    assert_eq!(
        text(&mut kernel, "span.text", &[HostValue::Usize(empty)]),
        ""
    );
    // The empty span at the start of the file is a different position.
    let start = fixture
        .source_map
        .empty_span(file)
        .expect("the file is known");
    let start = match kernel.push_span(start) {
        HostValue::Usize(word) => word,
        other => panic!("`push_span` did not produce a handle: {other:?}"),
    };
    assert_eq!(
        integer(&mut kernel, "span.column", &[HostValue::Usize(start)]),
        1
    );
}
