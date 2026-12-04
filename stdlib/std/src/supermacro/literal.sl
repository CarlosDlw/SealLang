//! One literal a macro parsed.
//!
//! A `Literal` is the token the compiler's parser accepted as a literal, so its
//! text is the literal exactly as the caller wrote it — digits and base
//! included, the suffix, the escapes of a string, the quotes — and it is the
//! token that goes back into an expansion. A macro that needs more than the
//! spelling reads `text`; the compiler never reinterprets a literal into a
//! different one.

module supermacro::literal;

use supermacro::token::Token;

/// One literal, with the token it was parsed from.
public struct Literal {
  token: Token,
}

// A literal is a token handle, so copying one copies the number.
impl Copy for Literal {}

impl Literal {
  /// Wraps a token that is a literal.
  ///
  /// The token is not re-checked: the parser already accepted it as a literal,
  /// and a construction from a token that is not one is a macro bug.
  public func from_token(token: Token) -> Literal {
    Literal { token: token }
  }

  /// Returns the literal's source text, exactly as it was written.
  @macro_helper
  public func text(self: *Literal) -> *str {
    (*self).token.text()
  }

  /// Returns a span handle covering the literal.
  @macro_helper
  public func span(self: *Literal) -> usize {
    (*self).token.span()
  }

  /// Returns the token the literal was parsed from.
  public func to_token(self: *Literal) -> Token {
    (*self).token
  }
}
