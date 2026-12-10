//! The assertion macros a program uses everywhere.
//!
//! These are ordinary library macros: they emit calls to the built-in `panic`,
//! so a failed run reports the caller's file and line and stops with a non-zero
//! status. They work in any build; the built-ins `assert`, `assert_eq`, and
//! `assert_ne` remain the shorthand a test file writes, and stay limited to test
//! and benchmark builds.
//!
//! Every macro here takes the message the way `format!` does: a literal with
//! holes, then the arguments for them, then any named field the holes select.
//! The message is evaluated only on the failing path, so a passing assertion
//! formats nothing.

module panic;

use supermacro::Expansion;
use supermacro::Expr;
use supermacro::Invocation;
use supermacro::Outcome;


/// Reports a failure and stops the run.
///
/// The report is the caller's line, and the message is formatted the way
/// `format!` formats one. With no arguments the message is the generic
/// `explicit panic`.
///
/// ```seal
/// panic!("the table has {} entries", count);
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func panic(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(panic::call::panic_call(
    input.tokens(),
    "explicit panic",
    input.span(),
  )))
}

/// Reports that a place the code promised to reach was reached.
///
/// Use it where the surrounding logic already proves the branch impossible: it
/// tells a reader that the failure means the code is wrong, not the input. The
/// message defaults to `internal error: entered unreachable code`.
///
/// ```seal
/// match value {
///   Option::Some(inner) => inner,
///   Option::None => unreachable!(),
/// }
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func unreachable(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(panic::call::panic_call(
    input.tokens(),
    "internal error: entered unreachable code",
    input.span(),
  )))
}

/// Reports work that the code has not done yet.
///
/// The message defaults to `not yet implemented`. A library that leaves a path
/// here stops a run instead of returning a wrong value.
///
/// ```seal
/// func compress(payload: *[u8]) -> Outcome<Vec<u8>> {
///   todo!("the windowed encoder")
/// }
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func todo(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(panic::call::panic_call(
    input.tokens(),
    "not yet implemented",
    input.span(),
  )))
}

/// Fails the run when the condition is false.
///
/// The assertion holds for any build. The condition is evaluated once and the
/// message only on the failing path, so a passing assertion formats nothing.
/// Without a message the report names the condition as the code wrote it.
///
/// ```seal
/// assert!(width > 0);
/// assert!(index < items.len(), "index {} is past {}", index, items.len());
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(condition: expr, message: format?, args: expr*, fields: field*)
)
public func assert(input: Invocation) -> Outcome<Expr> {
  panic::assertion::assertion_expansion(input, false)
}

/// Fails the run when two values differ.
///
/// Both values are read once: a place is borrowed, so it stays usable after the
/// assertion, and a temporary is kept alive for the report. The failure formats
/// both with the developer presentation, which is the requirement `{:?}` places
/// on them.
///
/// ```seal
/// assert_eq!(sum, 15);
/// assert_eq!(shape, expected, "the shapes differ");
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(left: expr, right: expr, message: format?, args: expr*, fields: field*)
)
public func assert_eq(input: Invocation) -> Outcome<Expr> {
  panic::equality::equality_expansion(input, true)
}

/// Fails the run when two values are equal.
///
/// It reads both values the way `assert_eq!` does and reports the same way.
///
/// ```seal
/// assert_ne!(handle, previous, "the handle was not advanced");
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(left: expr, right: expr, message: format?, args: expr*, fields: field*)
)
public func assert_ne(input: Invocation) -> Outcome<Expr> {
  panic::equality::equality_expansion(input, false)
}

/// Fails the run when the condition is false, in a build that checks.
///
/// The build enables debug assertions through `debug-assertions` in its profile
/// or through `--cfg debug_assertions`; every test and benchmark instance enables
/// them. The condition stays type-checked in every build and is evaluated only
/// where assertions are on, so the check costs nothing in a release build.
///
/// ```seal
/// debug_assert!(span.start <= span.end);
/// ```
@supermacro(
  budget(steps = 20_000_000),
  signature(condition: expr, message: format?, args: expr*, fields: field*)
)
public func debug_assert(input: Invocation) -> Outcome<Expr> {
  panic::assertion::assertion_expansion(input, true)
}

