//! One identifier a macro parsed.
//!
//! An `Ident` is the name plus the token it came from: the name for a lookup,
//! the token for anything that has to go back into an expansion. It is built by
//! the grammar (`Ident: Parse` parses one through the compiler's own parser), so
//! a value of this type is always a name the language accepts, spelled the way
//! the caller wrote it.

module supermacro::ident;

use supermacro::context::Context;
use supermacro::context::context_call_site;
use supermacro::context::context_def_site;
use supermacro::context::context_fresh;
use supermacro::context::token_context;
use supermacro::raw::context_ident_raw;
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

  /// Returns the context the name resolves in.
  @macro_helper
  public func context(self: *Ident) -> Context {
    token_context((*self).token)
  }

  /// Returns a new identifier written where the call was written.
  ///
  /// The name must be exactly one identifier; [`ident_with`] reports `E2328` at
  /// the call otherwise. A name built this way resolves against the caller's
  /// bindings, which is what a macro wants when it rewrites a name the caller
  /// can see.
  @macro_helper
  public func new(name: *str) -> Ident {
    call_ident(name, 0)
  }
}

/// Returns an identifier spelled `name` in `context`.
///
/// The name must be exactly one identifier: `E2328` is reported at the call for
/// an empty name, two tokens, or a name that does not lex, so the resulting
/// `Ident` is always one the language accepts. A span handle of `0` places the
/// token at the call.
@macro_helper
public func ident_with(name: *str, context: Context, span: usize) -> Ident {
  Ident::from_token(Token::from_handle(context_ident_raw(name, context.handle(), span)))
}

/// Returns an identifier visible where the call was written.
@macro_helper
public func call_ident(name: *str, span: usize) -> Ident {
  ident_with(name, context_call_site(), span)
}

/// Returns an identifier visible beside the macro.
@macro_helper
public func def_ident(name: *str, span: usize) -> Ident {
  ident_with(name, context_def_site(), span)
}

/// Returns an identifier private to this invocation.
@macro_helper
public func fresh_ident(name: *str, span: usize) -> Ident {
  ident_with(name, context_fresh(), span)
}
