//! Kernel tests: the order of checks at the boundary and the tables it owns.

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::handle::Handle;
use crate::tests::support::{Fixture, call, integer, lex, word};
use crate::value::HostValue;

#[test]
fn an_unknown_op_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(&mut kernel, "token.nope", &[]).expect_err("no such operation");
    assert_eq!(
        error,
        HostError::UnknownOperation {
            op: "token.nope".to_owned()
        }
    );
    assert_eq!(error.code().code(), "E2328");
    assert_eq!(kernel.stats().calls, 0, "a refused call is not dispatched");
}

#[test]
fn a_wrong_arity_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    let error = call(&mut kernel, "token.len", &[]).expect_err("no argument");
    assert_eq!(
        error,
        HostError::WrongArity {
            op: "token.len",
            expected: 1,
            found: 0
        }
    );
    assert_eq!(error.code().code(), "E2328");
    let error = call(
        &mut kernel,
        "token.len",
        &[HostValue::Usize(stream), HostValue::Usize(0)],
    )
    .expect_err("one argument too many");
    assert_eq!(
        error,
        HostError::WrongArity {
            op: "token.len",
            expected: 1,
            found: 2
        }
    );
}

#[test]
fn a_wrong_argument_kind_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error =
        call(&mut kernel, "token.lex", &[HostValue::Bool(true)]).expect_err("lex takes text");
    assert_eq!(
        error,
        HostError::WrongArgument {
            op: "token.lex",
            position: 0,
            expected: "text",
            found: "bool",
        }
    );
    assert_eq!(error.code().code(), "E2328");
    let error = call(&mut kernel, "token.len", &[HostValue::Text("a".to_owned())])
        .expect_err("len takes a stream");
    assert_eq!(
        error,
        HostError::WrongArgument {
            op: "token.len",
            position: 0,
            expected: "TokenStream",
            found: "text",
        }
    );
}

#[test]
fn a_stale_handle_is_e2327() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a + b");
    kernel.finish();
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(stream)])
        .expect_err("the invocation finished");
    assert_eq!(error, HostError::Stale { op: "token.len" });
    assert_eq!(error.code().code(), "E2327");
}

#[test]
fn a_handle_from_an_earlier_invocation_is_e2327() {
    let fixture = Fixture::new();
    // A kernel is one session's table: the invocation that runs in it ends with
    // `finish`, and the next invocation starts from empty slots whose
    // generations have moved on.
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a + b");
    kernel.finish();
    let reissued = lex(&mut kernel, "x");
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(stream)])
        .expect_err("the handle belongs to the invocation that finished");
    assert_eq!(error, HostError::Stale { op: "token.len" });
    assert_eq!(error.code().code(), "E2327");
    assert_ne!(reissued, stream, "a new object never reuses a live word");
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(reissued)]),
        1
    );
}

#[test]
fn a_handle_index_out_of_range_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    // The word keeps the stream's kind and generation and names a slot that was
    // never allocated.
    let forged = (stream & !0xffff_ffff) | 7;
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(forged)])
        .expect_err("there is no seventh stream");
    assert!(matches!(error, HostError::Invalid { .. }));
    assert_eq!(error.code().code(), "E2328");
    // The real stream is untouched by the refused call.
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
        1
    );
}

#[test]
fn a_negative_index_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b");
    // An index is a `usize` at the boundary, so "negative" arrives as a value
    // past the end of any stream. It is refused, not wrapped around.
    let error = call(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(u64::MAX)],
    )
    .expect_err("past the end");
    assert!(matches!(error, HostError::Invalid { .. }));
    assert_eq!(error.code().code(), "E2328");
    let error = call(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(u64::MAX),
            HostValue::Usize(0),
        ],
    )
    .expect_err("a range that starts past the end");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_forged_handle_word_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // A grant is a value the driver builds from a declaration; a macro cannot
    // construct one, and it cannot construct a handle either. Every invented
    // word is refused at the boundary instead of being looked up, and a live
    // handle of another kind is refused rather than reinterpreted.
    let tokens = crate::tests::support::tokens(&mut kernel, "a");
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    for word in [0, 1, u64::MAX, span] {
        let error = call(&mut kernel, "token.len", &[HostValue::Usize(word)])
            .expect_err("an invented word names no stream");
        assert_eq!(error.code().code(), "E2328");
    }
    assert_eq!(kernel.live(), (1, 1, 1));
}

#[test]
fn a_denied_capability_is_e2351() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // `span.text` reads source text, which is the one capability the default
    // grant withholds.
    let tokens = crate::tests::support::tokens(&mut kernel, "a + b");
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    let mut kernel = fixture.kernel();
    let error = call(&mut kernel, "span.text", &[HostValue::Usize(span)])
        .expect_err("the default grant has no `source`");
    assert_eq!(
        error,
        HostError::Denied {
            op: "span.text",
            capability: Capability::Source
        }
    );
    assert_eq!(error.code().code(), "E2351");
    assert_eq!(kernel.stats().denied, 1);
    assert_eq!(
        kernel.stats().calls,
        0,
        "a denied call never runs a handler"
    );
    assert!(!Grants::always().contains(Capability::Source));
}

#[test]
fn a_host_call_charges_the_budget() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b");
    assert_eq!(kernel.stats().streams, 1);
    assert_eq!(kernel.stats().tokens, 2);
    for _ in 0..3 {
        assert_eq!(
            integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
            2
        );
    }
    assert_eq!(kernel.stats().calls, 4, "lex once, then three length reads");
    assert_eq!(kernel.stats().denied, 0);
}

#[test]
fn the_handle_table_is_empty_after_the_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let tokens = crate::tests::support::tokens(&mut kernel, "a + b");
    let _ = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    assert_eq!(kernel.live(), (1, 3, 1));
    kernel.finish();
    assert_eq!(kernel.live(), (0, 0, 0));
    // A fresh invocation starts from empty tables, and the finished one's words
    // are stale rather than aliased.
    let next = lex(&mut kernel, "c");
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(next)]),
        1
    );
}

#[test]
fn handles_are_dense_and_order_stable() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = lex(&mut kernel, "a");
    let second = lex(&mut kernel, "b");
    let third = lex(&mut kernel, "c");
    let index = |word: u64| Handle::from_word(word).expect("a handle word").index();
    assert_eq!((index(first), index(second), index(third)), (0, 1, 2));
    assert_eq!(kernel.live().0, 3);
    assert_eq!(crate::tests::support::printed(&mut kernel, second), "b");
}

#[test]
fn a_freed_handle_is_not_reused_in_the_same_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = lex(&mut kernel, "a + b");
    kernel.finish();
    let second = lex(&mut kernel, "x");
    let index = |word: u64| Handle::from_word(word).expect("a handle word").index();
    assert_eq!(index(first), index(second), "the slot is reused");
    assert_ne!(first, second, "the word is not");
    assert_eq!(
        call(&mut kernel, "token.len", &[HostValue::Usize(first)]).expect_err("stale"),
        HostError::Stale { op: "token.len" }
    );
}
