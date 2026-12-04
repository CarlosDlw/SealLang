//! Cursor operations.
//!
//! A cursor is a position over one stream, so the tests pin the operations a
//! parser needs: look, move, rewind, enter a group, and parse with the real
//! grammar. A failure must leave the position where it was, because a parser
//! that backtracks depends on a failed probe not consuming input.

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::tests::support::{Fixture, boolean, call, integer, lex, text, word};
use crate::value::HostValue;

fn cursor(kernel: &mut crate::kernel::Kernel<'_>, source: &str) -> u64 {
    let stream = lex(kernel, source);
    word(kernel, "cursor.new", &[HostValue::Usize(stream)])
}

#[test]
fn a_new_cursor_starts_before_the_first_token() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a b");
    assert!(!boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(cursor)]
    ));
    let first = word(&mut kernel, "cursor.peek", &[HostValue::Usize(cursor)]);
    let bumped = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    assert_eq!(
        first, bumped,
        "peek does not move and bump returns the same token"
    );
    assert!(!boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(cursor)]
    ));
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    assert!(boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(cursor)]
    ));
}

#[test]
fn a_peek_at_the_end_is_a_boundary_error() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "");
    let error = call(&mut kernel, "cursor.peek", &[HostValue::Usize(cursor)])
        .expect_err("an empty stream has no token to peek");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_mark_rewinds_the_cursor() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a b c");
    let mark = integer(&mut kernel, "cursor.mark", &[HostValue::Usize(cursor)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    let reset = integer(
        &mut kernel,
        "cursor.reset",
        &[HostValue::Usize(cursor), HostValue::Usize(mark)],
    );
    assert_eq!(reset, mark);
    // The token after reset is the first token again, and two bumps from here
    // leave one token, not the end.
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    assert!(!boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(cursor)]
    ));
}

#[test]
fn a_reset_past_the_end_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a");
    let error = call(
        &mut kernel,
        "cursor.reset",
        &[HostValue::Usize(cursor), HostValue::Usize(50)],
    )
    .expect_err("a mark past the end is not a position");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn eat_moves_only_on_the_expected_kind() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a + b");
    let ident = kind_at(&mut kernel, "a + b", 0);
    let plus = kind_at(&mut kernel, "a + b", 1);
    assert!(boolean(
        &mut kernel,
        "cursor.eat",
        &[HostValue::Usize(cursor), HostValue::Usize(ident)]
    ));
    assert!(!boolean(
        &mut kernel,
        "cursor.eat",
        &[HostValue::Usize(cursor), HostValue::Usize(ident)]
    ));
    assert!(boolean(
        &mut kernel,
        "cursor.eat",
        &[HostValue::Usize(cursor), HostValue::Usize(plus)]
    ));
}

#[test]
fn expect_returns_the_token_or_reports_the_parser_failure() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a");
    let ident = kind_at(&mut kernel, "a", 0);
    let _ = word(
        &mut kernel,
        "cursor.expect",
        &[HostValue::Usize(cursor), HostValue::Usize(ident)],
    );
    let error = call(
        &mut kernel,
        "cursor.expect",
        &[HostValue::Usize(cursor), HostValue::Usize(ident)],
    )
    .expect_err("the stream ended");
    assert!(matches!(error, HostError::Parse { .. }));
}

#[test]
fn delimited_enters_a_group_and_moves_past_it() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // `token.lex` produces plain tokens; a group is what `token.group` builds.
    let content = lex(&mut kernel, "a, b");
    let group = word(&mut kernel, "token.group", &[HostValue::Usize(content)]);
    let tail = lex(&mut kernel, " c");
    let outer = word(
        &mut kernel,
        "token.concat",
        &[HostValue::Usize(group), HostValue::Usize(tail)],
    );
    let cursor = word(&mut kernel, "cursor.new", &[HostValue::Usize(outer)]);
    let inner = word(&mut kernel, "cursor.delimited", &[HostValue::Usize(cursor)]);
    assert_eq!(
        integer(&mut kernel, "cursor.mark", &[HostValue::Usize(inner)]),
        0
    );
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(inner)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(inner)]);
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(inner)]);
    assert!(boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(inner)]
    ));
    // The outer cursor moved past the whole group, so `c` is next.
    let next = word(&mut kernel, "cursor.peek", &[HostValue::Usize(cursor)]);
    assert_eq!(
        integer(&mut kernel, "token.kind", &[HostValue::Usize(next)]),
        kind_at(&mut kernel, " c", 0),
        "the token after the group is next on the outer cursor"
    );
}

#[test]
fn delimited_refuses_a_token_that_is_not_a_group() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a");
    let error = call(&mut kernel, "cursor.delimited", &[HostValue::Usize(cursor)])
        .expect_err("an identifier is not a group");
    assert!(matches!(error, HostError::Parse { .. }));
    // The failed entry did not consume the token.
    let again = call(&mut kernel, "cursor.delimited", &[HostValue::Usize(cursor)])
        .expect_err("still not a group");
    assert!(matches!(again, HostError::Parse { .. }));
}

#[test]
fn rest_is_the_tokens_the_cursor_has_not_passed() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a b c");
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    let rest = word(&mut kernel, "cursor.rest", &[HostValue::Usize(cursor)]);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(rest)]),
        2
    );
}

#[test]
fn span_covers_the_tokens_the_cursor_passed() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::from_capabilities([
        Capability::Emit,
        Capability::Source,
    ]));
    let cursor = cursor(&mut kernel, "a b c");
    let _ = word(&mut kernel, "cursor.bump", &[HostValue::Usize(cursor)]);
    let span = word(&mut kernel, "cursor.span", &[HostValue::Usize(cursor)]);
    let rendered = text(&mut kernel, "span.text", &[HostValue::Usize(span)]);
    assert_eq!(rendered.trim(), "a");
}

#[test]
fn advance_moves_by_top_level_tokens() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a b c");
    let position = integer(
        &mut kernel,
        "cursor.advance",
        &[HostValue::Usize(cursor), HostValue::Usize(2)],
    );
    assert_eq!(position, 2);
    let error = call(
        &mut kernel,
        "cursor.advance",
        &[HostValue::Usize(cursor), HostValue::Usize(2)],
    )
    .expect_err("only one token is left");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn parse_cursor_uses_the_real_grammar_and_advances() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "1 + 2, 3");
    let consumed = integer(
        &mut kernel,
        "parse.cursor",
        &[HostValue::Usize(cursor), HostValue::Usize(1)],
    );
    assert_eq!(consumed, 3);
    let next = word(&mut kernel, "cursor.peek", &[HostValue::Usize(cursor)]);
    assert_eq!(
        integer(&mut kernel, "token.kind", &[HostValue::Usize(next)]),
        kind_at(&mut kernel, "1 + 2, 3", 3)
    );
    let rest = word(&mut kernel, "cursor.rest", &[HostValue::Usize(cursor)]);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(rest)]),
        2
    );
}

#[test]
fn parse_cursor_counts_a_group_as_one_position() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let content = lex(&mut kernel, "a + b");
    let group = word(&mut kernel, "token.group", &[HostValue::Usize(content)]);
    let tail = lex(&mut kernel, " * c");
    let outer = word(
        &mut kernel,
        "token.concat",
        &[HostValue::Usize(group), HostValue::Usize(tail)],
    );
    let cursor = word(&mut kernel, "cursor.new", &[HostValue::Usize(outer)]);
    let consumed = integer(
        &mut kernel,
        "parse.cursor",
        &[HostValue::Usize(cursor), HostValue::Usize(1)],
    );
    assert_eq!(consumed, 7, "the group expands to five flat tokens");
    assert!(boolean(
        &mut kernel,
        "cursor.is_eof",
        &[HostValue::Usize(cursor)]
    ));
}

#[test]
fn a_failed_parse_leaves_the_cursor_alone() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "1 +");
    let error = call(
        &mut kernel,
        "parse.cursor",
        &[HostValue::Usize(cursor), HostValue::Usize(1)],
    )
    .expect_err("an incomplete expression does not parse");
    assert_eq!(error.code().code(), "E2312");
    assert_eq!(
        integer(&mut kernel, "cursor.mark", &[HostValue::Usize(cursor)]),
        0
    );
}

#[test]
fn a_forged_cursor_is_rejected() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(&mut kernel, "cursor.is_eof", &[HostValue::Usize(0)])
        .expect_err("zero is not a handle");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_cursor_handle_is_not_a_stream() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a");
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(cursor)])
        .expect_err("a cursor is not a stream");
    assert!(matches!(error, HostError::Invalid { .. }));
}

fn kind_at(kernel: &mut crate::kernel::Kernel<'_>, source: &str, index: usize) -> u64 {
    let stream = lex(kernel, source);
    let token = word(
        kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(index as u64)],
    );
    integer(kernel, "token.kind", &[HostValue::Usize(token)])
}

#[test]
fn a_finished_invocation_invalidates_its_cursors() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let cursor = cursor(&mut kernel, "a");
    kernel.finish();
    let error = call(&mut kernel, "cursor.is_eof", &[HostValue::Usize(cursor)])
        .expect_err("the cursor belonged to the invocation");
    assert_eq!(error.code().code(), "E2327");
}
