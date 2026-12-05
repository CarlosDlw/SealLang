//! The stream-list operations `quote!` repetition is built on.
//!
//! A list holds stream handles, never tokens: the entries are the streams the
//! macro built, with the contexts they already carry, so pushing and reading a
//! list cannot change a token's hygiene or span. The table is cleared with the
//! rest of the invocation, so a handle from a finished expansion is stale.

use crate::error::HostError;
use crate::tests::support::{Fixture, integer, lex, text, word};
use crate::value::HostValue;

#[test]
fn a_new_list_is_empty() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let list = word(&mut kernel, "list.new", &[]);
    assert_eq!(
        integer(&mut kernel, "list.len", &[HostValue::Usize(list)]),
        0
    );
}

#[test]
fn pushing_keeps_the_streams_in_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = lex(&mut kernel, "a");
    let second = lex(&mut kernel, "b");
    let list = word(&mut kernel, "list.new", &[]);
    assert_eq!(
        word(
            &mut kernel,
            "list.push",
            &[HostValue::Usize(list), HostValue::Usize(first)],
        ),
        1,
        "push answers with the new length"
    );
    assert_eq!(
        word(
            &mut kernel,
            "list.push",
            &[HostValue::Usize(list), HostValue::Usize(second)],
        ),
        2
    );
    let entry = word(
        &mut kernel,
        "list.at",
        &[HostValue::Usize(list), HostValue::Usize(0)],
    );
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(entry)]).trim_end(),
        "a",
        "the first stream pushed is the first one read"
    );
    let entry = word(
        &mut kernel,
        "list.at",
        &[HostValue::Usize(list), HostValue::Usize(1)],
    );
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(entry)]).trim_end(),
        "b"
    );
}

#[test]
fn an_index_past_the_end_is_invalid() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let list = word(&mut kernel, "list.new", &[]);
    let error = crate::tests::support::call(
        &mut kernel,
        "list.at",
        &[HostValue::Usize(list), HostValue::Usize(0)],
    )
    .expect_err("an empty list has no entries");
    assert_eq!(
        error,
        HostError::Invalid {
            op: "list.at",
            detail: "an index past the end of the list",
        }
    );
}

#[test]
fn a_stream_handle_is_not_a_list() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    let error = crate::tests::support::call(&mut kernel, "list.len", &[HostValue::Usize(stream)])
        .expect_err("a stream is not a list");
    assert_eq!(
        error,
        HostError::Invalid {
            op: "list.len",
            detail: "a handle of another kind",
        }
    );
}

#[test]
fn a_list_after_finish_is_stale() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let list = word(&mut kernel, "list.new", &[]);
    kernel.finish();
    let error = crate::tests::support::call(&mut kernel, "list.len", &[HostValue::Usize(list)])
        .expect_err("the invocation's tables are gone");
    assert_eq!(error, HostError::Stale { op: "list.len" });
    assert_eq!(error.code().code(), "E2327");
}
