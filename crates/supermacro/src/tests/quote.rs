//! The `token.quote` operation.
//!
//! A quoted literal is the only way a macro body writes tokens of its own: the
//! operation lexes the template's text and stamps every token with the
//! invocation's context, so the tokens resolve at the macro's definition site.
//! The span of each token is the span of the run that wrote it, which is what
//! makes a diagnostic on generated code name the template.

use seal_expand::{DefSiteId, Hygiene};
use seal_span::{FileName, Span};
use seal_symbol::SyntaxContextId;

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::tests::support::{Fixture, call, integer, text, word};
use crate::value::HostValue;

/// Returns a context of its own, as the front end allocates per invocation.
fn context() -> SyntaxContextId {
    Hygiene::new().fresh(DefSiteId::ROOT).0
}

/// Returns a kernel that may read source text and has a quote context.
fn quoting(fixture: &Fixture) -> crate::kernel::Kernel<'_> {
    let mut grants = Grants::always();
    grants.insert(Capability::Source);
    fixture.kernel_with(grants).with_quote_context(context())
}

#[test]
fn quoted_tokens_render_the_text_it_was_given() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    let stream = word(
        &mut kernel,
        "token.quote",
        &[HostValue::Text("a + b".to_owned())],
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
        3,
        "the text lexes into three tokens"
    );
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]).trim_end(),
        "a + b"
    );
}

#[test]
fn quoted_tokens_carry_the_invocations_context() {
    let fixture = Fixture::new();
    let ctx = context();
    let mut kernel = fixture
        .kernel_with(Grants::always())
        .with_quote_context(ctx);
    let stream = word(
        &mut kernel,
        "token.quote",
        &[HostValue::Text("a + b".to_owned())],
    );
    let first = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(0)],
    );
    assert_eq!(
        kernel.quoted_context(first),
        Some(ctx),
        "the literal's names resolve at the macro, not at the caller"
    );
}

#[test]
fn quoted_tokens_carry_the_call_span() {
    let fixture = Fixture::new();
    let file = fixture
        .source_map
        .add_file(FileName::virtual_name("<quote-site>"), "site".to_owned())
        .expect("a registerable file");
    let site = fixture
        .source_map
        .span(file, 0..4)
        .expect("a span inside the file");
    let mut kernel = quoting(&fixture);
    let quoted = match kernel.call("token.quote", &[HostValue::Text("a + b".to_owned())], site) {
        Ok(HostValue::Usize(stream)) => stream,
        other => panic!("`token.quote` did not return a stream: {other:?}"),
    };
    let first = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(quoted), HostValue::Usize(0)],
    );
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(first)]);
    assert_eq!(
        text(&mut kernel, "span.text", &[HostValue::Usize(span)]),
        "site",
        "every token of a run points at the run's span"
    );
}

#[test]
fn scalar_splices_build_the_literal_from_the_value() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    let cases = [
        ("token.quote_usize", HostValue::Usize(42), "42usize"),
        // The printer separates the sign from the magnitude; the tokens are
        // the same two a template writing `- 5i128` produces.
        ("token.quote_int", HostValue::Int(-5), "- 5i128"),
        (
            "token.quote_uint",
            HostValue::UInt(u128::MAX),
            "340282366920938463463374607431768211455u128",
        ),
        ("token.quote_bool", HostValue::Bool(true), "true"),
        ("token.quote_char", HostValue::Char('x'), "'x'"),
    ];
    for (op, value, expected) in cases {
        let stream = word(&mut kernel, op, std::slice::from_ref(&value));
        assert_eq!(
            text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]).trim_end(),
            expected,
            "`{op}` spells {value:?} as the literal a template would have written"
        );
    }
}

#[test]
fn the_smallest_signed_integer_quotes_itself() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    let stream = word(&mut kernel, "token.quote_int", &[HostValue::Int(i128::MIN)]);
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]).trim_end(),
        "- 170141183460469231731687303715884105728i128",
        "the magnitude of the smallest value fits its own literal"
    );
}

#[test]
fn a_character_splice_escapes_the_value_it_holds() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    for (value, expected) in [('\'', "'\\''"), ('\n', "'\\n'"), ('é', "'é'")] {
        let stream = word(&mut kernel, "token.quote_char", &[HostValue::Char(value)]);
        assert_eq!(
            text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]).trim_end(),
            expected,
            "the token is built from the value, so it is escaped once"
        );
    }
}

#[test]
fn a_scalar_splice_carries_the_invocations_context() {
    let fixture = Fixture::new();
    let ctx = context();
    let mut kernel = fixture
        .kernel_with(Grants::always())
        .with_quote_context(ctx);
    let stream = word(&mut kernel, "token.quote_usize", &[HostValue::Usize(7)]);
    let token = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(0)],
    );
    assert_eq!(
        kernel.quoted_context(token),
        Some(ctx),
        "a constructed token resolves where the template was written"
    );
}

#[test]
fn a_scalar_splice_without_a_context_is_invalid() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::always());
    let error = call(&mut kernel, "token.quote_int", &[HostValue::Int(1)])
        .expect_err("a kernel without a definition site cannot quote");
    assert_eq!(
        error,
        HostError::Invalid {
            op: "token.quote_int",
            detail: "an invocation without a definition site",
        }
    );
}

#[test]
fn a_scalar_splice_rejects_a_value_of_another_kind() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    let error = call(&mut kernel, "token.quote_int", &[HostValue::Usize(1)])
        .expect_err("a `usize` is not an `i128`");
    assert_eq!(
        error,
        HostError::WrongArgument {
            op: "token.quote_int",
            position: 0,
            expected: "i128",
            found: "usize",
        }
    );
}

#[test]
fn a_scalar_token_carries_the_span_it_was_quoted_at() {
    let fixture = Fixture::new();
    let file = fixture
        .source_map
        .add_file(FileName::virtual_name("<scalar-site>"), "site".to_owned())
        .expect("a registerable file");
    let site = fixture
        .source_map
        .span(file, 0..4)
        .expect("a span inside the file");
    let mut kernel = quoting(&fixture);
    let quoted = match kernel.call("token.quote_usize", &[HostValue::Usize(7)], site) {
        Ok(HostValue::Usize(stream)) => stream,
        other => panic!("`token.quote_usize` did not return a stream: {other:?}"),
    };
    let token = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(quoted), HostValue::Usize(0)],
    );
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(token)]);
    assert_eq!(
        text(&mut kernel, "span.text", &[HostValue::Usize(span)]),
        "site",
        "a constructed token is attributed to the expression that asked for it"
    );
}

#[test]
fn quoting_without_a_context_is_invalid() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(
        &mut kernel,
        "token.quote",
        &[HostValue::Text("a".to_owned())],
    )
    .expect_err("a kernel without a definition site cannot quote");
    assert_eq!(
        error,
        HostError::Invalid {
            op: "token.quote",
            detail: "an invocation without a definition site",
        }
    );
}

#[test]
fn quoting_requires_the_emit_capability() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel_with(Grants::none())
        .with_quote_context(context());
    let error = call(
        &mut kernel,
        "token.quote",
        &[HostValue::Text("a".to_owned())],
    )
    .expect_err("quoting creates tokens");
    assert_eq!(
        error,
        HostError::Denied {
            op: "token.quote",
            capability: Capability::Emit,
        }
    );
}

#[test]
fn an_empty_quote_is_an_empty_stream() {
    let fixture = Fixture::new();
    let mut kernel = quoting(&fixture);
    let stream = word(
        &mut kernel,
        "token.quote",
        &[HostValue::Text(String::new())],
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
        0
    );
    let _ = Span::default();
}
