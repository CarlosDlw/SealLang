//! The `parse.fragment` operation.
//!
//! The tests pin the two halves of the contract: the compiler's own parser is
//! what decides whether a token sequence is a construct, and the operation
//! reports the parser's failure with its span and message instead of a generic
//! boundary error.

use crate::error::HostError;
use crate::tests::support::{Fixture, call, integer, lex};
use crate::value::HostValue;

/// Parses `source` as kind `kind` and returns the consumed count.
fn parse(kind: u64, source: &str) -> u64 {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, source);
    integer(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(kind), HostValue::Usize(stream)],
    )
}

#[test]
fn an_expression_consumes_every_token_it_uses() {
    assert_eq!(parse(1, "1 + 2 * 3"), 5);
    assert_eq!(parse(1, "f(a, b)"), 6);
    assert_eq!(parse(1, "if a { b } else { c }"), 9);
}

#[test]
fn a_path_and_an_identifier_are_single_constructs() {
    assert_eq!(parse(8, "name"), 1);
    assert_eq!(parse(7, "std::mem::replace"), 5);
}

#[test]
fn a_literal_is_one_token() {
    assert_eq!(parse(9, "42"), 1);
    assert_eq!(parse(9, "\"text\""), 1);
}

#[test]
fn a_type_uses_the_type_grammar() {
    assert_eq!(parse(2, "Vec<i32, A>"), 6);
    assert_eq!(parse(2, "*mut TokenStream"), 3);
}

#[test]
fn a_pattern_uses_the_pattern_grammar() {
    assert_eq!(parse(3, "Some(value)"), 4);
}

#[test]
fn one_statement_and_one_item_parse() {
    assert_eq!(parse(5, "let a = 1;"), 5);
    assert_eq!(parse(4, "func add(a: usize) -> usize { a }"), 12);
}

#[test]
fn trailing_tokens_are_not_a_parse_failure() {
    // The caller decides whether the tokens after the expression are trailing;
    // the operation reports what the construct used and nothing more.
    assert_eq!(parse(1, "a + b , c"), 3);
}

#[test]
fn a_failure_carries_the_parsers_message_and_span() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "1 +");
    let error = call(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(1), HostValue::Usize(stream)],
    )
    .expect_err("an incomplete expression does not parse");
    match error {
        HostError::Parse { span, message } => {
            assert!(!message.is_empty(), "the parser names the expectation");
            assert!(span.lo() <= span.hi(), "the span is ordered");
        }
        other => panic!("expected a parse failure, got {other:?}"),
    }
}

#[test]
fn a_parse_failure_reports_e2312() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "let = 1;");
    let error = call(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(5), HostValue::Usize(stream)],
    )
    .expect_err("a malformed statement does not parse");
    assert_eq!(error.code().code(), "E2312");
}

#[test]
fn a_kind_outside_the_contract_is_a_boundary_error() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    let error = call(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(99), HostValue::Usize(stream)],
    )
    .expect_err("kind 99 is not in the table");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_forged_stream_is_rejected_before_the_parser_runs() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(1), HostValue::Usize(0)],
    )
    .expect_err("zero is not a handle");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn the_result_is_the_same_on_every_call() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a.b(c)");
    let args = [HostValue::Usize(1), HostValue::Usize(stream)];
    assert_eq!(
        integer(&mut kernel, "parse.fragment", &args),
        integer(&mut kernel, "parse.fragment", &args)
    );
}

#[test]
fn the_operation_is_in_the_table_with_a_stream_argument() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // A wrong argument kind is refused by the dispatch order, not the handler.
    let error = call(
        &mut kernel,
        "parse.fragment",
        &[HostValue::Usize(1), HostValue::Text("a".to_owned())],
    )
    .expect_err("text is not a stream");
    assert!(matches!(
        error,
        HostError::WrongArgument { position: 1, .. }
    ));
}
