//! The type a macro declares for its input.
//!
//! A bang macro binds its parameter before the body runs. `Invocation` and
//! `TokenStream` receive the call's tokens unchanged; any other type must
//! implement `MacroInput`, and the compiler parses the tokens into that type with
//! the language's grammar. A type that implements `Parse` gets `MacroInput` from
//! the blanket implementation below, so an author writes the parser once.
//!
//! The compiler calls the implementation inside the macro's own unit and budget,
//! before the body. A parse failure is `E2312` at the invocation, and tokens left
//! after a successful parse are also `E2312`: a macro never receives "almost" its
//! input.

module supermacro::input;

use core::result::Result;
use supermacro::cursor::Cursor;
use supermacro::parse::Parse;
use supermacro::parse::ParseError;

/// A type the compiler can build from an invocation's tokens.
///
/// The cursor arrives by value because it is a handle: the parse advances the
/// position the compiler holds, and the compiler reads the result from it. Taking
/// it by value is also what lets the compiler call the protocol from outside the
/// language, which cannot open a reference to storage the callee owns.
public trait MacroInput {
  /// Parses the invocation's tokens into the parameter value.
  func parse(cursor: Cursor) -> Result<Self, ParseError>;
}

impl<T: Parse> MacroInput for T {
  @macro_helper
  func parse(cursor: Cursor) -> Result<T, ParseError> {
    T::parse(cursor)
  }
}

/// Parses an invocation's tokens into the type a macro declares.
///
/// The compiler calls this entry once, before the body runs, with the handle of
/// a cursor it opened at the start of the invocation's stream. The parameter's
/// type is the entry's type argument, so the implementation the dispatch reaches
/// is the author's, and the failure it returns is the one the compiler reports as
/// `E2312` at the call.
///
/// The cursor is handed over by value, so this entry passes the position along
/// instead of naming a place the callee keeps: a value the compiler returns must
/// not borrow the frame that produced it.
@macro_helper
public func parse_input<T: MacroInput>(cursor: usize) -> Result<T, ParseError> {
  T::parse(Cursor::from_handle(cursor))
}

