//! The kernel's lifecycle: what one invocation leaves behind.
//!
//! A kernel is meant to serve successive invocations. `reset` empties every
//! table, keeps the memory it already allocated, and makes every handle the run
//! handed out stale. These tests pin that contract, and the cost of it.

use seal_lexer::{Token, TokenKind};
use seal_span::Span;

use crate::kernel::Kernel;
use crate::origin::Origin;
use crate::tests::support::{Fixture, call, integer, lex, tokens, word};
use crate::token::TokenBody;
use crate::value::HostValue;

/// Creates `count` tokens the way an operation does.
fn create_tokens(kernel: &mut Kernel<'_>, count: usize) {
    let span = Span::default();
    for _ in 0..count {
        kernel.insert_token(
            TokenBody::leaf(Token::new(TokenKind::Comma, span, false)),
            Origin::Source(span),
        );
    }
}

#[test]
fn creating_tokens_after_a_warm_up_allocates_nothing() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // The first run pays for the tables, the free list included: they grow to
    // hold ten thousand slots and to name all of them when they empty.
    create_tokens(&mut kernel, 10_000);
    kernel.reset();
    create_tokens(&mut kernel, 10_000);
    let emptied = seal_alloc_count::count_with(|| kernel.reset());
    assert_eq!(emptied, 0, "emptying a table reuses the slots it has");
    let second = seal_alloc_count::count_with(|| create_tokens(&mut kernel, 10_000));
    assert_eq!(
        second, 0,
        "a warmed token table serves the next run without asking the allocator"
    );
    assert_eq!(kernel.live().1, 10_000, "the second run's tokens are live");
}

#[test]
fn a_token_handle_does_not_survive_a_reset() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b");
    let first = tokens(&mut kernel, "a b")[0];
    kernel.reset();
    assert!(
        call(&mut kernel, "token.kind", &[HostValue::Usize(first)]).is_err(),
        "a token handle from before the reset is stale"
    );
    assert!(
        call(&mut kernel, "token.len", &[HostValue::Usize(stream)]).is_err(),
        "a stream handle from before the reset is stale"
    );
}

#[test]
fn a_builder_handle_does_not_survive_a_reset() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let anchor = tokens(&mut kernel, "S")[0];
    let builder = word(
        &mut kernel,
        "builder.new",
        &[HostValue::Usize(1), HostValue::Usize(anchor)],
    );
    kernel.reset();
    // Every argument is fresh, so only the builder itself can be refused.
    let declaration = lex(&mut kernel, "x: i32");
    assert!(
        call(
            &mut kernel,
            "builder.push",
            &[
                HostValue::Usize(builder),
                HostValue::Usize(3),
                HostValue::Usize(declaration),
            ],
        )
        .is_err(),
        "a builder from before the reset is stale, so `reset` clears its table"
    );
}

#[test]
fn a_reset_run_reports_the_same_shape_as_a_fresh_one() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = tokens(&mut kernel, "a b c");
    let first_stream = lex(&mut kernel, "a b c");
    let first_length = integer(&mut kernel, "token.len", &[HostValue::Usize(first_stream)]);
    kernel.reset();
    let second = tokens(&mut kernel, "a b c");
    let second_stream = lex(&mut kernel, "a b c");
    let second_length = integer(&mut kernel, "token.len", &[HostValue::Usize(second_stream)]);
    assert_eq!(
        first_length, second_length,
        "the same text is the same shape"
    );
    assert_ne!(
        first[0], second[0],
        "the next run hands out its own handles, not the ones before it"
    );
}
