//! What a macro returns.
//!
//! A definition's return type names the mode it produces, and its value says what
//! happened:
//!
//! - `Ok(expansion)` — the expansion; the compiler parses and lowers it where the
//!   call stood.
//! - `Failed(diagnostic)` — the macro refused the invocation. The diagnostic is
//!   reported with its labels, notes, helps, and suggestion, and the invocation
//!   expands to nothing, so the program fails with the macro's own explanation
//!   instead of a broken tree.
//! - `Partial(expansion, diagnostic)` — the expansion is usable, and the
//!   diagnostic is reported with it.
//!
//! The compiler reads the outcome by variant, so a macro that reports a failure
//! is the same shape as a macro that succeeds: one return type, one place to
//! decide. The diagnostic carries the structure; the compiler decides how to
//! print it, and never lets a macro choose a compiler error code.
//!
//! A macro that wants to report something and still expand calls
//! [`Diagnostic::emit`](supermacro::diagnostic::Diagnostic::emit) and returns
//! `Ok`; that is how a lint-like macro reports several findings in one pass.

module supermacro::outcome;

use supermacro::diagnostic::Diagnostic;
use supermacro::expansion::Expansion;

/// The result of one invocation, in the mode the macro produces.
public enum Outcome<M> {
  /// The expansion to lower.
  Ok(Expansion<M>),
  /// A refusal, with the diagnostic the compiler reports at the call.
  Failed(Diagnostic),
  /// The expansion to lower, with a diagnostic the compiler reports with it.
  Partial(Expansion<M>, Diagnostic),
}

impl<M> Outcome<M> {
  /// Returns a successful expansion.
  public func ok(expansion: Expansion<M>) -> Outcome<M> {
    Outcome::Ok(expansion)
  }

  /// Refuses the invocation with a message at the call.
  @macro_helper
  public func failed(message: *str) -> Outcome<M> {
    Outcome::Failed(Diagnostic::error(0, message))
  }

  /// Returns an expansion that is usable, reporting a warning at the call.
  @macro_helper
  public func partial(expansion: Expansion<M>, message: *str) -> Outcome<M> {
    Outcome::Partial(expansion, Diagnostic::warning(0, message))
  }
}

/// Returns a successful expansion.
public func ok<M>(expansion: Expansion<M>) -> Outcome<M> {
  Outcome::ok(expansion)
}

/// Refuses the invocation, reporting `diagnostic`.
public func fail<M>(diagnostic: Diagnostic) -> Outcome<M> {
  Outcome::Failed(diagnostic)
}

/// Refuses the invocation with a message at the call.
///
/// This is the degenerate diagnostic: no label of its own, so the compiler points
/// it at the invocation. A macro that can name the token to blame builds one with
/// [`Diagnostic::error`](supermacro::diagnostic::Diagnostic::error) instead.
@macro_helper
public func failed<M>(message: *str) -> Outcome<M> {
  Outcome::failed(message)
}

/// Returns an expansion that is usable, reporting `diagnostic` with it.
public func partial_with<M>(expansion: Expansion<M>, diagnostic: Diagnostic) -> Outcome<M> {
  Outcome::Partial(expansion, diagnostic)
}

/// Returns an expansion that is usable, reporting a warning at the call.
@macro_helper
public func partial<M>(expansion: Expansion<M>, message: *str) -> Outcome<M> {
  Outcome::partial(expansion, message)
}
