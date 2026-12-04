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
public trait MacroInput {
  /// Parses the invocation's tokens into the parameter value.
  func parse(cursor: *Cursor) -> Result<Self, ParseError>;
}

impl<T: Parse> MacroInput for T {
  @macro_helper
  func parse(cursor: *Cursor) -> Result<T, ParseError> {
    T::parse(cursor)
  }
}

