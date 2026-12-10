//! The tokens a panic reports.
//!
//! A report names the built-in `panic` at the call site, never inside a helper:
//! the location a failed run prints is the line that called `panic`, so a helper
//! that panicked on the macro's behalf would report its own body instead. What
//! the macro can share is the *shape* of the call, which is what this module
//! builds.
//!
//! The message is handed to `format!` exactly as the caller wrote it, so the
//! literal, the arguments, and their spans travel untouched and a hole that does
//! not match an argument is the formatting macro's own report, pointing at the
//! caller's literal. Only the `panic` call around them carries the invocation's
//! span, which is the line the run prints.

module panic::call;

use supermacro::Ident;
use supermacro::TokenStream;
use supermacro::fresh_ident;
use supermacro::quote::quote_at;
use supermacro::quote::quote_group;
use supermacro::quote::quote_join;
use supermacro::quote::quote_string;
use supermacro::quote::quote_text;

/// Returns the tokens of a call that reports `message`.
///
/// `message` is the argument list as the caller wrote it: empty reports the
/// `generic` text, and anything else is formatted before it is reported. The
/// formatted text lives in a local of the block, so the string is alive when
/// `panic` reads it.
@macro_helper
internal func panic_call(message: TokenStream, generic: *str, span: usize) -> TokenStream {
  if message.is_empty() {
    return text_call(generic, span);
  }
  let text = fresh_ident("__panic_message", 0);
  let mut block = quote_text("{ let ");
  block = quote_join(block, text.to_stream());
  // The quoted names resolve at this module, not at the caller: an expansion
  // says `string::String` and `fmt::format!` because this package is where they
  // are declared, and a caller that shadows neither keeps the meaning.
  block = quote_join(block, quote_text(": string::String = fmt::format!"));
  block = quote_join(block, quote_group(message));
  block = quote_join(block, quote_text("; "));
  block = quote_join(block, report_call(text, span));
  quote_join(block, quote_text(" }"))
}

/// Returns the tokens of a call that reports the literal `text`.
///
/// The literal holds `text` as its content, so the macro never writes an escape
/// of its own and the report is exactly the text the macro chose.
@macro_helper
internal func text_call(text: *str, span: usize) -> TokenStream {
  let mut call = quote_text("panic(");
  call = quote_join(call, quote_string(text));
  let call = quote_join(call, quote_text(")"));
  quote_at(call, span)
}

/// Returns the `panic` call that reports the local `message`.
///
/// The call carries the invocation's span, so the run names the line the program
/// wrote; the tokens around it keep the spans they arrived with.
@macro_helper
internal func report_call(message: Ident, span: usize) -> TokenStream {
  let mut call = quote_text("panic(");
  call = quote_join(call, message.to_stream());
  let call = quote_join(call, quote_text(".as_str())"));
  quote_at(call, span)
}
