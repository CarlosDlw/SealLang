//! Decimal text to value conversion.
//!
//! The trait in this module is the contract every type implements to be built
//! from text. `str::parse` is the call site: the turbofish selects the type, and
//! the trait answers for it.
//!
//! ```seal
//! let count = "42".parse::<i32>()?;
//! let ratio = "0.5".parse::<f64>()?;
//! ```
//!
//! Every parser reads the exact form the type documents: an optional sign, ASCII
//! digits, and nothing else. A leading `+` is accepted for every type; a leading
//! `-` only for a signed type. Whitespace, underscores, and a trailing `_` are
//! rejected, so a caller that wants to accept them trims or strips first. The
//! integer parsers reject a value outside the type's range instead of wrapping,
//! and the float parsers accept the usual decimal forms, an exponent, and the
//! special values `inf`, `-inf`, and `nan`.
//!
//! A failure carries the reason and the byte offset where the parse stopped, so
//! a diagnostic can point at the offending character instead of the whole text.

module from_str;

use fmt::Developer;
use fmt::Error;
use fmt::Format;
use fmt::Formatter;
use fmt::Human;
use result::Result;

/// A type that can be built from decimal text.
///
/// Implement it to make a type usable with `str::parse`:
///
/// ```seal
/// impl FromStr for Port {
///   func from_str(text: *str) -> Result<Port, ParseError> {
///     let value = text.parse::<u16>()?;
///     Port { number: value }
///   }
/// }
/// ```
///
/// The implementation owns the grammar it accepts. It returns
/// [`ParseError`] rather than panicking, so a bad input is an ordinary value.
public trait FromStr {
  /// Parses `text`, or reports why it is not a value of this type.
  func from_str(text: *str) -> Result<Self, ParseError>;
}

/// Why `FromStr` rejected its input.
public enum ParseErrorKind {
  /// The text holds no character to read.
  Empty,
  /// A character the type cannot accept appeared where a digit, a sign, or the
  /// end of the text belongs.
  InvalidDigit,
  /// The digits name a value outside the type's range.
  Overflow,
}

/// The reason a parse failed, and the byte where the failure was found.
///
/// `index` is a byte offset into the text: the offending character, or the text
/// length when the value ran past the last digit.
public struct ParseError {
  kind: ParseErrorKind,
  index: usize,
}

impl ParseError {
  /// Builds a failure at `index`.
  internal const func new(kind: ParseErrorKind, index: usize) -> ParseError {
    ParseError { kind: kind, index: index }
  }

  /// Returns the reason the parse failed.
  public func kind(self: *ParseError) -> ParseErrorKind {
    (*self).kind
  }

  /// Returns the byte offset where the parse stopped.
  public func index(self: *ParseError) -> usize {
    (*self).index
  }
}

impl Format<Human> for ParseError {
  func fmt(self: *ParseError, f: *mut Formatter) -> Result<(), Error> {
    let message = match (*self).kind {
      ParseErrorKind::Empty => "cannot parse a value from empty text",
      ParseErrorKind::InvalidDigit => "invalid character",
      ParseErrorKind::Overflow => "value out of range for this type",
    };
    f.text(message)?;
    f.text(" at byte ")?;
    f.integer((*self).index as i128, 64)
  }
}

impl Format<Developer> for ParseError {
  func fmt(self: *ParseError, f: *mut Formatter) -> Result<(), Error> {
    f.text("ParseError::")?;
    f.text(match (*self).kind {
      ParseErrorKind::Empty => "Empty",
      ParseErrorKind::InvalidDigit => "InvalidDigit",
      ParseErrorKind::Overflow => "Overflow",
    })?;
    f.text(" at byte ")?;
    f.integer((*self).index as i128, 64)
  }
}

impl<'a> error::Error<'a> for ParseError {}
