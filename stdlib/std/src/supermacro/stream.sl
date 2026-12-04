//! The tokens a macro works with.
//!
//! A `TokenStream` is the compiler's own token sequence. The value holds an
//! opaque handle: the kernel owns the tokens, so a macro passes a stream around
//! without copying it, and the compiler decides what the tokens are. The handle
//! is not part of the surface — a macro reaches it only through the constructors
//! and accessors here, which is what lets the representation change without
//! touching a macro.
//!
//! A group counts once: `len` is the number of top-level tokens, so `( a, b )`
//! is one token and its content is reachable through a cursor, not through
//! `at`. The accessors carry `@macro_helper`, because they read the kernel's
//! tables and a host call needs an invocation to dispatch into.

module supermacro::stream;

use supermacro::raw::token_at;
use supermacro::raw::token_is_empty;
use supermacro::raw::token_len;
use supermacro::raw::token_slice;
use supermacro::raw::token_stream;
use supermacro::raw::token_to_text;
use supermacro::token::Token;

/// A sequence of tokens known to the compiler by an opaque handle.
public struct TokenStream {
  handle: usize,
}

// A stream is a handle, so copying one copies the number, not the tokens.
impl Copy for TokenStream {}

impl TokenStream {
  /// Wraps the handle a kernel operation returned.
  ///
  /// The handle must come from the invocation or from an operation the
  /// invocation ran in this same expansion. A handle from another expansion is
  /// stale, a number a macro made up is invalid, and both are reported at the
  /// boundary rather than read (`E2328`).
  public func from_handle(handle: usize) -> TokenStream {
    TokenStream { handle: handle }
  }

  /// Returns the handle the stream is known by.
  ///
  /// The only meaningful use is handing the stream back to the compiler, either
  /// in an [`Expansion`](supermacro::expansion::Expansion) or to another kernel
  /// operation that takes a stream.
  public func handle(self: *TokenStream) -> usize {
    (*self).handle
  }

  /// Returns a stream holding `token`.
  ///
  /// This is how a value that carries a token — an [`Ident`](supermacro::ident::Ident),
  /// a [`Literal`](supermacro::literal::Literal) — goes back into an expansion.
  @macro_helper
  public func of(token: Token) -> TokenStream {
    TokenStream::from_handle(token_stream(token.handle()))
  }

  /// Returns how many top-level tokens the stream holds.
  @macro_helper
  public func len(self: *TokenStream) -> usize {
    token_len((*self).handle)
  }

  /// Returns whether the stream holds no tokens.
  @macro_helper
  public func is_empty(self: *TokenStream) -> bool {
    token_is_empty((*self).handle)
  }

  /// Returns the token at `index`, in stream order.
  ///
  /// The index has to be less than `len`; one at or past the end is refused at
  /// the boundary rather than wrapping around.
  @macro_helper
  public func at(self: *TokenStream, index: usize) -> Token {
    Token::from_handle(token_at((*self).handle, index))
  }

  /// Returns the tokens between `start` and `end`, end exclusive.
  ///
  /// A range outside the stream is refused at the boundary.
  @macro_helper
  public func slice(self: *TokenStream, start: usize, end: usize) -> TokenStream {
    TokenStream::from_handle(token_slice((*self).handle, start, end))
  }

  /// Renders the stream as source text that lexes back to the same tokens.
  @macro_helper
  public func to_text(self: *TokenStream) -> *str {
    token_to_text((*self).handle)
  }
}
