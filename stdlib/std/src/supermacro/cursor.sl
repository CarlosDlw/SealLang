//! A position over a stream of tokens.
//!
//! A cursor is the input side of parsing. It never copies the tokens: the kernel
//! owns them and the cursor remembers where it stands, so a mark and a reset are
//! cheap and a group is entered without flattening its delimiters. The surface
//! hides the handle, but the operations are the kernel's, which is what keeps a
//! macro from reading a token the compiler did not give it.
//!
//! Every method that reaches the kernel carries `@macro_helper`: it is callable
//! only from a macro body or from another helper, so a host operation always has
//! an invocation to dispatch into. A failed `expect` or `delimited` reports the
//! parser's failure (`E2312`) at the token that did not match.
//!
//! A cursor is a handle, so a copy of one names the same position: advancing a
//! copy advances the original. That is what makes `parse` usable as a method —
//! the parser moves the cursor it was given — and it is why a speculative parse
//! starts from [`Cursor::fork`], which gets a position of its own. A parse that
//! reports a failure leaves the cursor wherever it stopped, so a fork is also
//! the way to discard a half-consumed attempt.

module supermacro::cursor;

use core::option::Option;
use core::result::Result;
use supermacro::parse::Parse;
use supermacro::parse::ParseError;
use supermacro::raw::cursor_advance;
use supermacro::raw::cursor_bump;
use supermacro::raw::cursor_delimited;
use supermacro::raw::cursor_eat;
use supermacro::raw::cursor_expect;
use supermacro::raw::cursor_fork;
use supermacro::raw::cursor_is_eof;
use supermacro::raw::cursor_is_group;
use supermacro::raw::cursor_mark;
use supermacro::raw::cursor_new;
use supermacro::raw::cursor_peek;
use supermacro::raw::cursor_reset;
use supermacro::raw::cursor_rest;
use supermacro::raw::cursor_span;
use supermacro::raw::cursor_trivia;
use supermacro::raw::cursor_ungroup;
use supermacro::raw::parse_cursor;
use supermacro::stream::TokenStream;
use supermacro::token::Token;

/// A position over one stream's tokens.
public struct Cursor {
  handle: usize,
}

// A cursor is a handle, so copying one copies the number, not the stream.
impl Copy for Cursor {}

impl Cursor {
  /// Opens a cursor before the first token of `stream`.
  @macro_helper
  public func new(stream: TokenStream) -> Cursor {
    Cursor { handle: cursor_new(stream.handle()) }
  }

  /// Wraps the handle a kernel operation returned.
  public func from_handle(handle: usize) -> Cursor {
    Cursor { handle: handle }
  }

  /// Returns the handle the cursor is known by.
  public func handle(self: *Cursor) -> usize {
    (*self).handle
  }

  /// Returns a cursor with this cursor's stream and position.
  ///
  /// The fork is independent: a bump, a parse, or a reset on it leaves this
  /// cursor where it was. Use it for a speculative parse, and use `mark` and
  /// `reset` when the decision never leaves the current cursor.
  @macro_helper
  public func fork(self: *Cursor) -> Cursor {
    Cursor { handle: cursor_fork((*self).handle) }
  }

  /// Returns whether the cursor passed every token.
  @macro_helper
  public func is_eof(self: *Cursor) -> bool {
    cursor_is_eof((*self).handle)
  }

  /// Returns whether the token at the cursor is a delimited group.
  ///
  /// A group is one token, so the cursor stands at the whole `( ... )` rather
  /// than at its opening delimiter.
  @macro_helper
  public func is_group(self: *Cursor) -> bool {
    cursor_is_group((*self).handle)
  }

  /// Returns the token at the cursor without moving it.
  @macro_helper
  public func peek(self: *Cursor) -> Option<Token> {
    if cursor_is_eof((*self).handle) {
      Option::None
    } else {
      Option::Some(Token::from_handle(cursor_peek((*self).handle)))
    }
  }

  /// Returns the token at the cursor and moves past it.
  @macro_helper
  public func bump(self: *Cursor) -> Option<Token> {
    if cursor_is_eof((*self).handle) {
      Option::None
    } else {
      Option::Some(Token::from_handle(cursor_bump((*self).handle)))
    }
  }

  /// Moves past the current token when it has the given kind tag.
  @macro_helper
  public func eat(self: *Cursor, kind: usize) -> bool {
    cursor_eat((*self).handle, kind)
  }

  /// Returns the current token and moves past it, or reports the mismatch.
  @macro_helper
  public func expect(self: *Cursor, kind: usize) -> Token {
    Token::from_handle(cursor_expect((*self).handle, kind))
  }

  /// Returns the current token when it has the given kind, or reports why not.
  ///
  /// Unlike [`Cursor::expect`], a mismatch is a value rather than an error: the
  /// cursor is left untouched so the caller can try another branch. The message
  /// and span are the parser's, matching what `expect` would have reported.
  @macro_helper
  public func try_expect(self: *Cursor, kind: usize) -> Result<Token, ParseError> {
    match self.peek() {
      Option::Some(token) => {
        if token.kind() == kind {
          Result::Ok(self.expect(kind))
        } else {
          Result::Err(ParseError::of(
            "expected a token of another kind",
            token.span(),
          ))
        }
      }
      Option::None => Result::Err(ParseError::of(
        "the input ended before the expected token",
        self.span(),
      )),
    }
  }

  /// Returns the position the cursor can return to.
  @macro_helper
  public func mark(self: *Cursor) -> usize {
    cursor_mark((*self).handle)
  }

  /// Returns the cursor to a mark.
  @macro_helper
  public func reset(self: *Cursor, mark: usize) {
    let _position = cursor_reset((*self).handle, mark);
  }

  /// Moves the cursor forward by a number of top-level tokens.
  @macro_helper
  public func advance(self: *Cursor, count: usize) {
    let _position = cursor_advance((*self).handle, count);
  }

  /// Returns a span handle covering the tokens the cursor passed.
  @macro_helper
  public func span(self: *Cursor) -> usize {
    cursor_span((*self).handle)
  }

  /// Enters the delimited group at the cursor and returns a cursor over its content.
  @macro_helper
  public func delimited(self: *Cursor) -> Cursor {
    Cursor { handle: cursor_delimited((*self).handle) }
  }

  /// Enters the group at the cursor, or reports why there is none.
  ///
  /// Unlike [`Cursor::delimited`], a token that is not a group is a value
  /// rather than an error: the cursor is left untouched, and the message and
  /// span are the parser's.
  @macro_helper
  public func try_delimited(self: *Cursor) -> Result<Cursor, ParseError> {
    match self.peek() {
      Option::Some(token) => {
        if self.is_group() {
          Result::Ok(self.delimited())
        } else {
          Result::Err(ParseError::of("expected a delimited group", token.span()))
        }
      }
      Option::None => Result::Err(ParseError::of(
        "the input ended before a delimited group",
        self.span(),
      )),
    }
  }

  /// Returns the content of the delimited group at the cursor without moving it.
  ///
  /// The token has to be a group; ask `is_group` first, because this operation
  /// refuses anything else rather than guessing.
  @macro_helper
  public func ungroup(self: *Cursor) -> TokenStream {
    TokenStream::from_handle(cursor_ungroup((*self).handle))
  }

  /// Returns the comments between the previous token and the one at the cursor.
  ///
  /// A comment is trivia, so it is not part of any token stream the compiler
  /// parsed. The returned stream holds one token per comment, in source order;
  /// its kind is one of the tags [`supermacro::comment`] names, and its text is
  /// the comment exactly as written. Before the first token of a call the
  /// comments start at the argument group's opening delimiter.
  ///
  /// A stream that holds a comment cannot be an expansion: a comment is trivia,
  /// so returning one is refused instead of being printed.
  @macro_helper
  public func trivia(self: *Cursor) -> TokenStream {
    TokenStream::from_handle(cursor_trivia((*self).handle))
  }

  /// Returns the tokens the cursor has not passed.
  @macro_helper
  public func rest(self: *Cursor) -> TokenStream {
    TokenStream::from_handle(cursor_rest((*self).handle))
  }

  /// Parses the remaining tokens as one construct and advances past it.
  ///
  /// The kind is the `parse.fragment` kind, and the result is how many tokens the
  /// construct used. Tokens after it are left for the caller.
  @macro_helper
  public func parse(self: *Cursor, kind: usize) -> usize {
    parse_cursor((*self).handle, kind)
  }

  /// Parses `T` at the cursor with its own `Parse` implementation.
  ///
  /// This is the method form of [`supermacro::parse::parse_as`]: the cursor
  /// arrives by value because it is a handle, so the parse advances the position
  /// the caller holds. Pass a [`Cursor::fork`] when the position must survive a
  /// failure.
  @macro_helper
  public func parse_as<T: Parse>(self: *Cursor) -> Result<T, ParseError> {
    T::parse((*self))
  }
}
