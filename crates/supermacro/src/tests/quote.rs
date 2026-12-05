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
