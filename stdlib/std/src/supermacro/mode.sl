//! The modes a bang macro can produce.
//!
//! A mode is a marker type, not a value: it names the grammar the compiler
//! parses an expansion with and the position the call may occupy. `Outcome<Expr>`
//! is a macro that produces an expression, so a call to it is valid where an
//! expression belongs and `E2311` anywhere else. The markers are empty because
//! nothing is ever constructed from them.

module supermacro::mode;

/// An expression.
public struct Expr {}

/// A single item.
public struct Item {}

/// One or more items.
public struct Items {}

/// A statement in a block.
public struct Stmt {}

/// A type.
public struct Ty {}

/// A pattern.
public struct Pat {}

/// Raw tokens whose grammar is the position the call occupies.
///
/// This is the escape hatch for a macro that emits a construct the typed
/// constructors do not model. The driver parses the output in the position of
/// the invocation, so the same definition can produce an expression at one call
/// and an item at another.
public struct Tokens {}
