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
//! private; a body builds one with [`of`](Expansion::of) and reads it with
//! [`tokens`](Expansion::tokens).

module supermacro::expansion;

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
