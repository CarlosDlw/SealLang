//! What a macro returns.
//!
//! A definition's return type names the mode it produces, and its value says what
//! happened:
//!
//! - `Ok(expansion)` — the expansion; the compiler parses and lowers it where the
//!   call stood.
//! - `Failed(message)` — the macro refused the invocation. The message is
//!   reported at the call, and the invocation expands to nothing, so the program
//!   fails with the macro's own explanation instead of a broken tree.
//! - `Partial(expansion, message)` — the expansion is usable, and the message is
//!   reported as a warning at the call.
//!
//! The compiler reads the outcome by variant, so a macro that reports a failure
//! is the same shape as a macro that succeeds: one return type, one place to
//! decide. The constructors below are ordinary functions, and a macro body calls
//! them like any other helper of its unit.

module supermacro::outcome;

use supermacro::expansion::Expansion;

/// The result of one invocation, in the mode the macro produces.
public enum Outcome<M> {
  /// The expansion to lower.
  Ok(Expansion<M>),
  /// A refusal, with the message the compiler reports at the call.
  Failed(*str),
  /// The expansion to lower, with a message the compiler reports as a warning.
  Partial(Expansion<M>, *str),
}

/// Returns a successful expansion.
public func ok<M>(expansion: Expansion<M>) -> Outcome<M> {
  Outcome::Ok(expansion)
}

/// Refuses the invocation, reporting `message` at the call.
public func failed<M>(message: *str) -> Outcome<M> {
  Outcome::Failed(message)
}

/// Returns an expansion that is usable, reporting `message` as a warning.
public func partial<M>(expansion: Expansion<M>, message: *str) -> Outcome<M> {
  Outcome::Partial(expansion, message)
}
