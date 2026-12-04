//! One identifier a macro parsed.
//!
//! An `Ident` is the name plus the token it came from: the name for a lookup,
//! the token for anything that has to go back into an expansion. It is built by
//! the grammar (`Ident: Parse` parses one through the compiler's own parser), so
//! a value of this type is always a name the language accepts, spelled the way
//! the caller wrote it.

module supermacro::ident;

use supermacro::token::Token;

/// One identifier, with the token it was parsed from.
public struct Ident {
  token: Token,
}

// An identifier is a token handle, so copying one copies the number.
impl Copy for Ident {}

impl Ident {
  /// Wraps a token that is an identifier.
  ///
  /// The token is not re-checked: the parser already accepted it as a name, and
  /// a construction from a token that is not one is a macro bug.
  public func from_token(token: Token) -> Ident {
    Ident { token: token }
  }

  /// Returns the name as it was written.
  @macro_helper
  public func name(self: *Ident) -> *str {
    (*self).token.text()
  }

  /// Returns a span handle covering the name.
  @macro_helper
  public func span(self: *Ident) -> usize {
    (*self).token.span()
  }

  /// Returns the token the identifier was parsed from.
  public func to_token(self: *Ident) -> Token {
    (*self).token
  }
}
