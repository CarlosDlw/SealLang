//! One token a macro reads.
//!
//! A `Token` is the compiler's token by an opaque handle. It is a value of its
//! own, not a stream: the kernel refuses a token where a stream is expected and
//! the other way around (`E2328`), so the two cannot be confused by accident.
//! The token keeps the span the caller wrote, which is what makes a diagnostic
//! about it point at the source.
//!
//! The accessors call host operations, so they carry `@macro_helper`: they are
//! reachable only from a macro body, where an invocation exists to dispatch
//! into.

module supermacro::token;

use supermacro::raw::token_kind;
use supermacro::raw::token_span;
use supermacro::raw::token_text;

/// One token known to the compiler by an opaque handle.
public struct Token {
  handle: usize,
}

// A token is a handle, so copying one copies the number, not the token.
impl Copy for Token {}

impl Token {
  /// Wraps the handle a kernel operation returned.
  public func from_handle(handle: usize) -> Token {
    Token { handle: handle }
  }

  /// Returns the handle the token is known by.
  public func handle(self: *Token) -> usize {
    (*self).handle
  }

  /// Returns the token's stable kind tag.
  @macro_helper
  public func kind(self: *Token) -> usize {
    token_kind((*self).handle)
  }

  /// Returns a span handle covering the token.
  @macro_helper
  public func span(self: *Token) -> usize {
    token_span((*self).handle)
  }

  /// Returns the token's source text.
  @macro_helper
  public func text(self: *Token) -> *str {
    token_text((*self).handle)
  }
}
