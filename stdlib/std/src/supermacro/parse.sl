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
//! advances the cursor past what it consumed and leaves any following tokens
//! untouched, so the caller decides whether they are trailing.
//!
//! A cursor is a handle: the parser advances the cursor it was given, which is
//! what makes a `Parse` implementation usable as one step of another parser. A
//! caller that wants to try something and discard it forks first.

module supermacro::parse;

use core::option::Option;
use core::result::Result;
use supermacro::cursor::Cursor;
use supermacro::ident::Ident;
use supermacro::literal::Literal;
use supermacro::path::Path;
use supermacro::stream::TokenStream;
use supermacro::token::Token;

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
/// The cursor arrives by value because it is a handle: the parser advances the
/// position the caller holds, and the caller reads the result from that position.
/// Reading the tokens takes a reference to it, so an implementation writes its
/// parser the way any other cursor code reads them. A caller that must not be
/// advanced passes a [`Cursor::fork`].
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

/// Parses `T` with its own `Parse` implementation.
///
/// This is the generic form of the entries above: a type that implements `Parse`
/// is parsed by the implementation an author wrote, and the compiler's grammar
/// does the work inside it. The cursor arrives by value and the parse advances
/// the position the caller holds, so a caller that must keep the position passes
/// a [`Cursor::fork`]. Taking it by value is also what makes the entry callable
/// with a type parameter: a result that names `T` cannot be built from a borrow
/// of a local (`E5004`), and a cursor is only a position, so nothing is lost.
@macro_helper
public func parse_as<T: Parse>(cursor: Cursor) -> Result<T, ParseError> {
  T::parse(cursor)
}

impl Parse for Token {
  /// Parses one token tree: a single token, or one balanced group.
  @macro_helper
  func parse(cursor: Cursor) -> Result<Token, ParseError> {
    let probe = cursor.fork();
    match probe.peek() {
      Option::Some(token) => {
        let _parsed = parse_tt(&cursor);
        Result::Ok(token)
      }
      Option::None => Result::Err(ParseError::of("expected a token", cursor.span())),
    }
  }
}

impl Parse for TokenStream {
  /// Parses every remaining token as the stream itself.
  @macro_helper
  func parse(cursor: Cursor) -> Result<TokenStream, ParseError> {
    let rest = cursor.rest();
    cursor.advance(rest.len());
    Result::Ok(rest)
  }
}

impl Parse for Ident {
  /// Parses one identifier with the language's grammar.
  @macro_helper
  func parse(cursor: Cursor) -> Result<Ident, ParseError> {
    let probe = cursor.fork();
    match probe.peek() {
      Option::Some(token) => {
        let _parsed = parse_ident(&cursor);
        Result::Ok(Ident::from_token(token))
      }
      Option::None => Result::Err(ParseError::of("expected an identifier", cursor.span())),
    }
  }
}

impl Parse for Literal {
  /// Parses one literal with the language's grammar.
  @macro_helper
  func parse(cursor: Cursor) -> Result<Literal, ParseError> {
    let probe = cursor.fork();
    match probe.peek() {
      Option::Some(token) => {
        let _parsed = parse_literal(&cursor);
        Result::Ok(Literal::from_token(token))
      }
      Option::None => Result::Err(ParseError::of("expected a literal", cursor.span())),
    }
  }
}

impl Parse for Path {
  /// Parses one path and keeps the tokens it covered.
  @macro_helper
  func parse(cursor: Cursor) -> Result<Path, ParseError> {
    let all = cursor.rest();
    let parsed = parse_path(&cursor);
    let after = cursor.rest();
    let taken = all.len() - after.len();
    Result::Ok(Path::of(all.slice(0, taken), parsed.span()))
  }
}
