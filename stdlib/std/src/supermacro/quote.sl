//! Token construction for `quote!` templates.
//!
//! A `quote!` template is lowered into calls to these functions: the template
//! starts from [`quote_empty`], a maximal run of literal tokens becomes
//! [`quote_text`], and every hole becomes [`quote_join`] over the value's
//! [`to_stream`] conversion. The constructors carry `@macro_helper` because they
//! call the kernel.
//!
//! The kernel stamps every token [`quote_text`] produces with the invocation's
//! context, so a name the template writes resolves at the macro's definition
//! site. A spliced value's tokens keep the contexts they arrived with, so a
//! token the caller wrote still names what it named at the call site.
//!
//! The conversions are inherent methods rather than a protocol: a protocol impl
//! method cannot carry `@macro_helper`, and every conversion but a stream's
//! calls a kernel operation. When protocol impls can be helpers the methods move
//! behind `impl Tokenize for ...` with no change to the templates.

module supermacro::quote;

use supermacro::diagnostic::Diagnostic;
use supermacro::ident::Ident;
use supermacro::literal::Literal;
use supermacro::path::Path;
use supermacro::raw::token_balanced;
use supermacro::raw::token_concat;
use supermacro::raw::token_empty;
use supermacro::raw::token_group;
use supermacro::raw::token_quote;
use supermacro::raw::token_quote_bool;
use supermacro::raw::token_quote_char;
use supermacro::raw::token_quote_int;
use supermacro::raw::token_quote_str;
use supermacro::raw::token_quote_uint;
use supermacro::raw::token_quote_usize;
use supermacro::raw::token_respan;
use supermacro::stream::TokenStream;
use supermacro::streams::StreamList;
use supermacro::token::Token;

/// Returns a stream with no tokens.
@macro_helper
public func quote_empty() -> TokenStream {
  TokenStream::from_handle(token_empty())
}

/// Lexes `text` into tokens that resolve at the macro's definition site.
///
/// The compiler lexes the text, so a template reproduces the tokens it spells.
/// Every token carries the invocation's context; the span of each one is the
/// span of the run that wrote it, which is what makes a diagnostic on generated
/// code name the template line.
@macro_helper
public func quote_text(text: *str) -> TokenStream {
  TokenStream::from_handle(token_quote(text))
}

/// Returns one string literal whose content is `text`.
///
/// A macro that reports caller text as part of a message uses this: the literal
/// holds the text itself, so a quote, a backslash, or a newline inside it needs no
/// escape written by the macro, and the printed source reads back as the same
/// value.
@macro_helper
public func quote_string(text: *str) -> TokenStream {
  TokenStream::from_handle(token_quote_str(text))
}

/// Returns `stream` with every token reporting at `span`.
///
/// A macro that reports at the caller's line respans what it reports: a quoted
/// token otherwise carries the template line, and the run prints that line
/// instead of the call. Nothing else about the tokens changes — the context each
/// one resolves with stays as it was.
@macro_helper
public func quote_at(stream: TokenStream, span: usize) -> TokenStream {
  TokenStream::from_handle(token_respan(stream.handle(), span))
}

/// Returns `stream` as one parenthesized group.
///
/// A template that calls another macro spells the call's argument group with
/// this: the group is one token, so the call reads as the caller wrote it even
/// though the stream it wraps is flat. The group carries the invocation's
/// context like every quoted token, and the tokens inside keep the contexts they
/// arrived with.
@macro_helper
public func quote_group(stream: TokenStream) -> TokenStream {
  TokenStream::from_handle(token_group(stream.handle()))
}

/// Returns the tokens of `left` followed by the tokens of `right`.
///
/// A splice uses this: the left side is the stream built so far, the right side
/// is the spliced value's tokens with the contexts they already carry.
@macro_helper
public func quote_join(left: TokenStream, right: TokenStream) -> TokenStream {
  TokenStream::from_handle(token_concat(left.handle(), right.handle()))
}

/// Returns the tokens of `left` followed by the tokens of `right`, when `right`
/// stays inside the group it is spliced into.
///
/// A stream is flat, so an unbalanced splice does not fail on its own: its
/// closer would close the template's group early and the tokens after it would
/// rebalance outside, silently changing what the template wrote. A splice inside
/// a group is therefore checked when it is joined. The macro's diagnostic names
/// the mistake at the call, and the expansion fails instead of producing code
/// that reads differently from the template.
@macro_helper
public func quote_join_in_group(left: TokenStream, right: TokenStream) -> TokenStream {
  if !token_balanced(right.handle()) {
    Diagnostic::error(
      0,
      "a splice inside a group has unbalanced delimiters; move them into the template or splice a balanced value",
    )
    .emit();
  }
  quote_join(left, right)
}

impl TokenStream {
  /// Returns the stream itself: a stream is already a splice.
  public func to_stream(self: *TokenStream) -> TokenStream {
    *self
  }
}

impl Token {
  /// Returns a stream holding the token, with the context it carries.
  @macro_helper
  public func to_stream(self: *Token) -> TokenStream {
    TokenStream::of(*self)
  }
}

impl Ident {
  /// Returns a stream holding the identifier's token.
  @macro_helper
  public func to_stream(self: *Ident) -> TokenStream {
    TokenStream::of((*self).to_token())
  }
}

impl Literal {
  /// Returns a stream holding the literal's token.
  @macro_helper
  public func to_stream(self: *Literal) -> TokenStream {
    TokenStream::of((*self).to_token())
  }
}

impl Path {
  /// Returns a stream holding the path's tokens.
  public func to_stream(self: *Path) -> TokenStream {
    (*self).tokens()
  }
}

impl usize {
  /// Returns a stream holding the value as a `usize` literal.
  @macro_helper
  public func to_stream(self: *usize) -> TokenStream {
    TokenStream::from_handle(token_quote_usize(*self))
  }
}

impl i128 {
  /// Returns a stream holding the value as an `i128` literal.
  @macro_helper
  public func to_stream(self: *i128) -> TokenStream {
    TokenStream::from_handle(token_quote_int(*self))
  }
}

impl u128 {
  /// Returns a stream holding the value as a `u128` literal.
  @macro_helper
  public func to_stream(self: *u128) -> TokenStream {
    TokenStream::from_handle(token_quote_uint(*self))
  }
}

impl bool {
  /// Returns a stream holding `true` or `false`.
  @macro_helper
  public func to_stream(self: *bool) -> TokenStream {
    TokenStream::from_handle(token_quote_bool(*self))
  }
}

impl char {
  /// Returns a stream holding the value as a character literal.
  @macro_helper
  public func to_stream(self: *char) -> TokenStream {
    TokenStream::from_handle(token_quote_char(*self))
  }
}

/// Returns the list's streams, with `separator` between one and the next.
///
/// This is what `#( #values )<separator>*` lowers to. An empty list is the empty
/// stream, so a repetition adds nothing; an empty separator joins the streams
/// directly. The separator is lexed like a template run, so it carries the
/// invocation's context like any other literal.
@macro_helper
public func quote_repeat(values: StreamList, separator: TokenStream) -> TokenStream {
  let mut stream = quote_empty();
  let mut index: usize = 0;
  while index < values.len() {
    if index > 0 && !separator.is_empty() {
      stream = quote_join(stream, separator);
    }
    stream = quote_join(stream, values.at(index));
    index += 1;
  }
  stream
}

/// Repeats over `values`, requiring at least one element.
///
/// `+` is the range `*` already covers minus the empty case, so this checks the
/// length and hands the rest to [`quote_repeat`]. An empty list is a mistake in
/// the macro's input, and the diagnostic is the macro's own: the expansion
/// reports it at the call site instead of producing nothing.
@macro_helper
public func quote_repeat_one_or_more(values: StreamList, separator: TokenStream) -> TokenStream {
  if values.len() == 0 {
    Diagnostic::error(0, "a `+` repetition needs at least one element").emit();
    return quote_empty();
  }
  quote_repeat(values, separator)
}

/// Returns the single element of `values`, or nothing when the list is empty.
///
/// `?` is the empty-or-one form: zero elements produce nothing, one element is
/// spliced as it is, and more than one is the macro's error, because the
/// template asked for at most one.
@macro_helper
public func quote_repeat_optional(values: StreamList) -> TokenStream {
  let count = values.len();
  if count == 0 {
    return quote_empty();
  }
  if count > 1 {
    Diagnostic::error(0, "a `?` repetition accepts at most one element").emit();
    return quote_empty();
  }
  values.at(0)
}
