//! The tokens a macro produced.
//!
//! An `Expansion<M>` says two things at once: these are the tokens, and they are
//! meant to be read as the mode `M`. The mode is what the compiler parses them
//! with after the body returns, so an `Expansion<Expr>` that does not hold an
//! expression is `E2330` at the token that broke it — a misplaced call is
//! reported at the invocation, never as a malformed tree.
//!
//! The type carries no position of its own: the position comes from where the
//! call stands, and the mode is what the definition declared. The compiler
//! compares the two before the body runs (`E2311`). The representation is
//! private; a body builds one with [`of`](Expansion::of) or one of the typed
//! constructors and reads it with [`tokens`](Expansion::tokens).
//!
//! The typed constructors are the preferred spelling for a known mode: `expr`,
//! `ty`, `pat`, `stmt`, `item`, and `items` say what the tokens mean at the
//! construction site. `raw` is the escape hatch: it produces `Expansion<Tokens>`,
//! whose grammar is the position of the call, so one definition can serve an
//! expression call and an item call.

module supermacro::expansion;

use supermacro::decl::DeclList;
use supermacro::mode::Expr;
use supermacro::mode::Item;
use supermacro::mode::Items;
use supermacro::mode::Pat;
use supermacro::mode::Stmt;
use supermacro::mode::Tokens;
use supermacro::mode::Ty;
use supermacro::stream::TokenStream;

/// The tokens of a finished expansion, in the mode they are meant to be read.
public struct Expansion<M> {
  stream: TokenStream,
}

// An expansion is a handle, so it is copied rather than moved into a call.
impl<M> Copy for Expansion<M> {}

impl<M> Expansion<M> {
  /// Wraps the tokens the macro produced.
  ///
  /// The tokens are parsed when the call is finished, in the mode `M` names, so
  /// the compiler — not the macro — decides whether they fit.
  public func of(stream: TokenStream) -> Expansion<M> {
    Expansion { stream: stream }
  }

  /// Returns the tokens the expansion carries.
  public func tokens(self: *Expansion<M>) -> TokenStream {
    (*self).stream
  }
}

impl Expansion<Ty> {
  /// Wraps tokens as a type.
  ///
  /// The associated spelling exists because the free `ty` constructor lives in
  /// the prelude; the surface name `supermacro::ty` is the type module.
  public func ty(stream: TokenStream) -> Expansion<Ty> {
    Expansion::of(stream)
  }
}

impl Expansion<Tokens> {
  /// Wraps raw tokens whose grammar is the position of the call.
  ///
  /// The associated spelling exists because the free `raw` constructor lives
  /// in the prelude; the surface name `supermacro::raw` is the kernel module.
  public func raw(stream: TokenStream) -> Expansion<Tokens> {
    Expansion::of(stream)
  }
}

impl Expansion<Items> {
  /// Wraps a built declaration list as an item expansion.
  ///
  /// The declarations keep their order. An empty list is a valid `Items`
  /// expansion: a macro may remove the declaration it was called on.
  @macro_helper
  public func items(declarations: DeclList) -> Expansion<Items> {
    Expansion::of(declarations.to_tokens())
  }
}

/// Wraps tokens as an expression.
public func expr(stream: TokenStream) -> Expansion<Expr> {
  Expansion::of(stream)
}

/// Wraps tokens as a type.
public func ty(stream: TokenStream) -> Expansion<Ty> {
  Expansion::of(stream)
}

/// Wraps tokens as a pattern.
public func pat(stream: TokenStream) -> Expansion<Pat> {
  Expansion::of(stream)
}

/// Wraps tokens as a statement.
public func stmt(stream: TokenStream) -> Expansion<Stmt> {
  Expansion::of(stream)
}

/// Wraps tokens as one declaration.
public func item(stream: TokenStream) -> Expansion<Item> {
  Expansion::of(stream)
}

/// Wraps tokens whose grammar is the position of the call.
///
/// This is the escape hatch for a construct the typed constructors do not
/// model. The driver validates the output in the position of the invocation,
/// so a definition that produces `Tokens` may be called where an expression, a
/// statement, or an item belongs.
public func raw(stream: TokenStream) -> Expansion<Tokens> {
  Expansion::of(stream)
}
