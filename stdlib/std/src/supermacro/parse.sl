//! Parsing with the language's own grammar.
//!
//! Each entry point runs the compiler's parser over the tokens a cursor has not
//! passed and advances the cursor by the top-level tokens the construct used.
//! The grammar is not copied here: the parser that accepts a program accepts a
//! macro's input, so a construct the language rejects never becomes a value a
//! macro uses.
//!
//! The entry points call `Cursor::parse`, so they carry `@macro_helper` and are
//! reachable only from a macro body. A token sequence that does not parse reports
//! the parser's message and span as `E2312` at the invocation. A successful parse
//! leaves any following tokens untouched, and the caller decides whether they are
//! trailing.

module supermacro::parse;

use core::result::Result;
use supermacro::cursor::Cursor;

/// The first failure of one parse.
///
/// The message is the parser's own, and the span names the token that broke the
/// construct. The compiler reports both at the invocation as `E2312`.
public struct ParseError {
  message: *str,
  span: usize,
}

// An error is a message and a span, so it is copied rather than moved.
impl Copy for ParseError {}

impl ParseError {
  /// Creates an error with the parser's message and span.
  public func of(message: *str, span: usize) -> ParseError {
    ParseError { message: message, span: span }
  }

  /// Returns the parser's message.
  public func message(self: *ParseError) -> *str {
    (*self).message
  }

  /// Returns a span handle covering the token that broke the parse.
  public func span(self: *ParseError) -> usize {
    (*self).span
  }
}

/// A type the compiler can parse from a cursor with the language's grammar.
///
/// The cursor arrives by value, as a copy of the position: the parser advances
/// the copy, and the caller's cursor keeps what it had. Reading the tokens takes
/// a reference to that copy, so an implementation writes its parser the way any
/// other cursor code reads them.
public trait Parse {
  /// Parses one value, or reports where the input stopped matching.
  func parse(cursor: Cursor) -> Result<Self, ParseError>;
}

/// The result of one parse: its token count and the span it covered.
public struct Parsed {
  consumed: usize,
  span: usize,
}

// A parsed range is two numbers, so it is copied rather than moved.
impl Copy for Parsed {}

impl Parsed {
  /// Returns how many tokens the construct used.
  public func consumed(self: *Parsed) -> usize {
    (*self).consumed
  }

  /// Returns a span handle covering the construct.
  public func span(self: *Parsed) -> usize {
    (*self).span
  }
}

@macro_helper
internal func parse_kind(cursor: *Cursor, kind: usize) -> Parsed {
  let consumed = cursor.parse(kind);
  Parsed { consumed: consumed, span: cursor.span() }
}

/// Parses one expression.
@macro_helper
public func parse_expr(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 1)
}

/// Parses one type.
@macro_helper
public func parse_ty(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 2)
}

/// Parses one pattern.
@macro_helper
public func parse_pat(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 3)
}

/// Parses one item.
@macro_helper
public func parse_item(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 4)
}

/// Parses one statement.
@macro_helper
public func parse_stmt(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 5)
}

/// Parses one block.
@macro_helper
public func parse_block(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 6)
}

/// Parses one path.
@macro_helper
public func parse_path(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 7)
}

/// Parses one identifier.
@macro_helper
public func parse_ident(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 8)
}

/// Parses one literal.
@macro_helper
public func parse_literal(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 9)
}

/// Parses one token tree.
@macro_helper
public func parse_tt(cursor: *Cursor) -> Parsed {
  parse_kind(cursor, 10)
}
