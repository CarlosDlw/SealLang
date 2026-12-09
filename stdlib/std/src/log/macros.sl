//! The structured logging macros.
//!
//! Each macro shares the format literal and argument list of the formatting
//! macros, so a record's message is written the same way as printed text, and
//! adds the two things a log record needs: a level and a target.
//!
//! A named argument is a field, named by the `{name}` hole that selects it, so
//! the name's bytes come from the literal rather than from generated code:
//!
//! ```seal
//! info!("user {user} loaded {count} rows", user = user, count = count);
//! ```
//!
//! That call logs one message and two fields, `user` and `count`. A positional
//! argument, as in `info!("loaded {count} rows", count)`, contributes message
//! text only. An optional `target:` prefix overrides the default target, which
//! is the module path of the invocation:
//!
//! ```seal
//! error!(target: "db", "connection lost: {code}", code = code);
//! ```
//!
//! The level gate runs before any argument is evaluated, so a build that
//! filters out a level costs one comparison per call and evaluates nothing
//! else: no argument, no timestamp, no allocation. The target is evaluated
//! before the gate because it is the filter key itself.

module log;

/// Logs a record at the error level.
///
/// The level is the most severe one a filter can leave enabled. A record at this
/// level describes a failure the program cannot continue past, so it is the only
/// level a filter keeps when it narrows to a single one.
@supermacro(
  budget(steps = 20_000_000),
  signature(target: keyword?, message: format?, args: expr*, fields: field*)
)
public func error(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 7)
}

/// Logs a record at the warn level.
///
/// A warning names something that went wrong but did not stop the program: a
/// retry that succeeded, a value that fell back to its default.
@supermacro(
  budget(steps = 20_000_000),
  signature(target: keyword?, message: format?, args: expr*, fields: field*)
)
public func warn(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 8)
}

/// Logs a record at the info level.
///
/// Info is the level of the events a running program is expected to report:
/// startup, shutdown, and the milestones between them.
@supermacro(
  budget(steps = 20_000_000),
  signature(target: keyword?, message: format?, args: expr*, fields: field*)
)
public func info(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 9)
}

/// Logs a record at the debug level.
///
/// Debug records describe what the program is doing step by step. They are
/// expected to be filtered out in production and enabled while diagnosing.
@supermacro(
  budget(steps = 20_000_000),
  signature(target: keyword?, message: format?, args: expr*, fields: field*)
)
public func debug(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 10)
}

/// Logs a record at the trace level.
///
/// Trace is the most detailed level: it records the fine-grained events, such as
/// each item of a loop, that debug is too coarse to show.
@supermacro(
  budget(steps = 20_000_000),
  signature(target: keyword?, message: format?, args: expr*, fields: field*)
)
public func trace(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 11)
}
