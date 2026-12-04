//! What a macro returns.
//!
//! A definition's return type names the mode it produces, and its value says what
//! happened:
//!
//! - `Outcome::Ok(expansion)` — the expansion; the compiler parses and lowers it
//!   where the call stood.
//! - `Outcome::Failed(message)` — the macro refused the invocation. The message
//!   is reported at the call, and the invocation expands to nothing, so the
//!   program fails with the macro's own explanation instead of a broken tree.
//! - `Outcome::Partial(expansion, message)` — the expansion is usable, and the
//!   message is reported as a warning at the call.
//!
//! The variants are values a body constructs directly. A macro body runs before
//! the program's own functions exist, so it cannot call a constructor function
//! (`E2363`); the compiler reads the outcome by variant, which is why a macro
//! that reports a failure is the same shape as a macro that succeeds: one return
//! type, one place to decide.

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
