//! What `assert!` and `debug_assert!` emit.
//!
//! The condition and the message are the caller's tokens, so the expansion
//! carries them unchanged: the condition is evaluated once, and the message —
//! literal and arguments — is evaluated only when the condition is false.
//!
//! A condition without a message reports the condition itself, written back as
//! source text, which is what makes a failed run name the expectation without
//! the caller repeating it.

module panic::assertion;

use supermacro::Cursor;
use supermacro::Diagnostic;
use supermacro::Expansion;
use supermacro::Expr;
use supermacro::Invocation;
use supermacro::Outcome;
use supermacro::TokenStream;
use supermacro::parse_expr;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_join;
use supermacro::quote::quote_text;
use panic::call::panic_call;
use panic::call::text_call;

/// Returns the tokens of one assertion.
///
/// `gated` marks `debug_assert!`: the assertion then sits behind the build's
/// `debug_assertions` flag, so its condition and its message are checked in
/// every build and evaluated only where assertions are on.
@macro_helper
internal func assertion_expansion(input: Invocation, gated: bool) -> Outcome<Expr> {
  let stream = input.tokens();
  if stream.is_empty() {
    return Outcome::Failed(
      Diagnostic::error(0, "an assertion needs a condition")
        .help("write the condition the run must find true, as in `assert!(ready)`"),
    );
  }
  let cursor = Cursor::new(stream);
  let parsed = parse_expr(&cursor);
  let consumed = cursor.mark();
  if consumed == 0 || parsed.consumed() == 0 {
    return Outcome::Failed(
      Diagnostic::error(stream.at(0).span(), "this is not a condition")
        .help("write one expression that evaluates to a `bool`, as in `assert!(ready)`"),
    );
  }
  let condition = stream.slice(0, consumed);
  let mut message = quote_empty();
  if consumed < stream.len() {
    if stream.at(consumed).kind() != 39 {
      return Outcome::Failed(
        Diagnostic::error(stream.at(consumed).span(), "expected `,` after the condition")
          .help("separate the condition from its message with `,`"),
      );
    }
    message = stream.slice(consumed + 1, stream.len());
  }
  let span = input.span();
  let call = if message.is_empty() {
    condition_report(condition, span)
  } else {
    panic_call(message, "assertion failed", span)
  };
  let mut body = quote_text("{ ");
  if gated {
    body = quote_join(body, quote_text("if "));
    if supermacro::build::debug_assertions() {
      body = quote_join(body, quote_text("true"));
    } else {
      body = quote_join(body, quote_text("false"));
    }
    body = quote_join(body, quote_text(" { "));
  }
  body = quote_join(body, quote_text("if !("));
  body = quote_join(body, condition);
  body = quote_join(body, quote_text(") { "));
  body = quote_join(body, call);
  body = quote_join(body, quote_text(" }"));
  if gated {
    body = quote_join(body, quote_text(" }"));
  }
  body = quote_join(body, quote_text(" }"));
  Outcome::Ok(Expansion::of(body))
}

/// Returns the report for a condition that came without a message.
///
/// The text is the condition as the caller wrote it, written back as one literal
/// by the kernel, so a condition holding a quote or a backslash reports itself
/// exactly and needs no escape written here.
@macro_helper
func condition_report(condition: TokenStream, span: usize) -> TokenStream {
  let mut text = string::String::with_capacity(32);
  text.push_str("assertion failed: ");
  text.push_str(condition.to_text());
  text_call(text.as_str(), span)
}
