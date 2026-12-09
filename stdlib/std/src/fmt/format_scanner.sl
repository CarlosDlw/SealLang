//! Escape-aware scanning for format literals.
//!
//! A format macro sees the literal token exactly as the caller wrote it. The
//! cooked literal the program receives is shorter whenever an escape or a line
//! continuation is written, so hole offsets have to be computed in cooked
//! bytes while the parser still reads raw bytes.
//!
//! This module is the one place that knows the string escape table. It never
//! interprets a format specification; the parser above it does that.

module fmt::format_scanner;

use core::result::Result;

/// Why a format literal or argument list was rejected.
///
/// The kind is a value, not a message: a macro unit borrows the caller's literal
/// while it parses, and an error that carried a `*str` would keep that borrow
/// alive across the functions that report it.
internal enum FormatProblem {
  ScanEnded,
  TrailingBackslash,
  LineContinuation,
  UnknownEscape,
  HexEscapeLength,
  HexEscapeAscii,
  UnicodeEscapeBrace,
  UnicodeEscapeLength,
  UnicodeEscapeDigits,
  UnicodeEscapeValue,
  HexDigit,
  NotLiteral,
  TooLarge,
  TooManyHoles,
  NestedBrace,
  UnterminatedHole,
  UnmatchedBrace,
  EscapedSelector,
  SelectorOutOfRange,
  MissingSelector,
  SpecColon,
  JustificationTooLarge,
  PrecisionDigits,
  EscapedPresentation,
  FillWithoutAlign,
  UnknownPresentation,
  TrailingSpec,
  TooManyArguments,
  NamedArgumentExpression,
  EmptyArgument,
  NotAnExpression,
  DuplicateNamed,
  MissingComma,
  MixedSelectors,
  MissingPositional,
  MissingNamed,
  UnusedNamed,
  UnusedPositional,
  SinkComma,
  LiteralComma,
  ExpectedLiteral,
  SinkRequired,
  TargetInvalid,
}

impl Copy for FormatProblem {}

impl FormatProblem {
  /// Returns the message the macro reports for this problem.
  ///
  /// `ExpectedLiteral` and `SinkRequired` name the macro that rejected the
  /// call, so the macro reports them itself; this table answers for the rest.
  internal func message(self: *FormatProblem) -> *str {
    match *self {
      FormatProblem::ScanEnded => "the format literal ended early",
      FormatProblem::TrailingBackslash => "the format literal ends in a backslash",
      FormatProblem::LineContinuation => "a line continuation must follow the line break",
      FormatProblem::UnknownEscape => "the format literal contains an unknown escape",
      FormatProblem::HexEscapeLength => "a hexadecimal escape needs exactly two digits",
      FormatProblem::HexEscapeAscii => "a string hexadecimal escape must be ASCII",
      FormatProblem::UnicodeEscapeBrace => "a Unicode escape needs a braced scalar value",
      FormatProblem::UnicodeEscapeLength => "a Unicode escape has at most six digits",
      FormatProblem::UnicodeEscapeDigits => "a Unicode escape needs one to six digits",
      FormatProblem::UnicodeEscapeValue => "a Unicode escape names an invalid scalar value",
      FormatProblem::HexDigit => "a hexadecimal digit is invalid",
      FormatProblem::NotLiteral => "the format must be an ordinary string literal",
      FormatProblem::TooLarge => "the format literal is too large",
      FormatProblem::TooManyHoles => "the format literal has too many holes",
      FormatProblem::NestedBrace => "a format hole cannot contain an unescaped `{`",
      FormatProblem::UnterminatedHole => "the format literal has an unterminated hole",
      FormatProblem::UnmatchedBrace => "the format literal has an unmatched `}`",
      FormatProblem::EscapedSelector => "a format selector cannot start with an escape",
      FormatProblem::SelectorOutOfRange => "a positional selector is out of range",
      FormatProblem::MissingSelector => "a format hole needs a positional or named selector",
      FormatProblem::SpecColon => "a format specification must start with `:`",
      FormatProblem::JustificationTooLarge => "a format width or precision is too large",
      FormatProblem::PrecisionDigits => "a format precision needs a decimal number",
      FormatProblem::EscapedPresentation => "a presentation cannot be written as an escape",
      FormatProblem::FillWithoutAlign => "a fill character requires an alignment",
      FormatProblem::UnknownPresentation => "unknown format presentation",
      FormatProblem::TrailingSpec => "the format specification has trailing characters",
      FormatProblem::TooManyArguments => "the format argument list is too large",
      FormatProblem::NamedArgumentExpression => "a named format argument needs an expression",
      FormatProblem::EmptyArgument => "a format argument is empty",
      FormatProblem::NotAnExpression => "a format argument is not an expression",
      FormatProblem::DuplicateNamed => "a named format argument is duplicated",
      FormatProblem::MissingComma => "expected `,` between format arguments",
      FormatProblem::MixedSelectors => "automatic and explicit positional format arguments cannot be mixed",
      FormatProblem::MissingPositional => "a format hole refers to a missing positional argument",
      FormatProblem::MissingNamed => "a format hole refers to a missing named argument",
      FormatProblem::UnusedNamed => "a named format argument is never used",
      FormatProblem::UnusedPositional => "a positional format argument is never used",
      FormatProblem::SinkComma => "a format macro expects a comma after its sink",
      FormatProblem::LiteralComma => "a format macro expects a comma after its format literal",
      FormatProblem::ExpectedLiteral => "a format macro expects a string literal as its first argument",
      FormatProblem::SinkRequired => "a format macro requires a sink",
      FormatProblem::TargetInvalid => "a `target:` prefix needs an expression",
    }
  }
}

/// The first rejection of a format literal or argument list.
internal struct FormatError {
  /// What was rejected.
  public problem: FormatProblem,
  /// The source span the diagnostic points at.
  public span: usize,
  /// The raw byte offset inside the literal, or zero for an argument error.
  public offset: usize,
}

impl FormatError {
  /// Creates an error with its problem, span, and raw offset.
  internal func of(problem: FormatProblem, span: usize, offset: usize) -> FormatError {
    FormatError {
      problem: problem,
      span: span,
      offset: offset,
    }
  }
}

/// One raw character and the cooked bytes it contributes.
internal struct Step {
  /// The raw byte offset of the next character.
  public next: usize,
  /// The number of cooked bytes this character contributes.
  public cooked: usize,
  /// The character for ordinary text, or a placeholder for an escape.
  public value: char,
  /// Whether the character came from a backslash escape.
  public escaped: bool,
}

impl Copy for Step {}

/// Returns the raw character at `index` and its cooked width.
///
/// The lexer already accepted the literal, so a malformed escape here is an
/// internal parser error rather than a caller error. It is still reported as a
/// value so the macro never indexes past the literal.
internal func scan_step(text: *str, index: usize) -> Result<Step, FormatError> {
  if index >= text.len() {
    return Result::Err(FormatError::of(FormatProblem::ScanEnded, 0, index));
  }
  let value = text.char_at(index);
  if value != '\\' {
    let width = value.len_utf8();
    return Result::Ok(Step {
      next: index + width,
      cooked: width,
      value: value,
      escaped: false,
    });
  }

  if index + 1 >= text.len() {
    return Result::Err(FormatError::of(FormatProblem::TrailingBackslash, 0, index));
  }
  let escape = text.char_at(index + 1);
  match escape {
    '0' => Result::Ok(escaped_step(index + 2, 1, '\0')),
    't' => Result::Ok(escaped_step(index + 2, 1, '\t')),
    'n' => Result::Ok(escaped_step(index + 2, 1, '\n')),
    'r' => Result::Ok(escaped_step(index + 2, 1, '\r')),
    '"' => Result::Ok(escaped_step(index + 2, 1, '"')),
    '\'' => Result::Ok(escaped_step(index + 2, 1, '\'')),
    '\\' => Result::Ok(escaped_step(index + 2, 1, '\\')),
    'x' => scan_hex_escape(text, index),
    'u' => scan_unicode_escape(text, index),
    '\n' => scan_continuation(text, index + 2),
    '\r' => {
      if index + 2 >= text.len() || text.char_at(index + 2) != '\n' {
        return Result::Err(FormatError::of(
          FormatProblem::LineContinuation,
          0,
          index,
        ));
      }
      scan_continuation(text, index + 3)
    }
    _ => Result::Err(FormatError::of(
      FormatProblem::UnknownEscape,
      0,
      index,
    )),
  }
}

func escaped_step(next: usize, cooked: usize, value: char) -> Step {
  Step {
    next: next,
    cooked: cooked,
    value: value,
    escaped: true,
  }
}

func scan_hex_escape(text: *str, index: usize) -> Result<Step, FormatError> {
  if index + 4 > text.len() {
    return Result::Err(FormatError::of(
      FormatProblem::HexEscapeLength,
      0,
      index,
    ));
  }
  let high = hex_digit(text.char_at(index + 2));
  let low = hex_digit(text.char_at(index + 3));
  match high {
    Result::Ok(high_value) => match low {
      Result::Ok(low_value) => {
        let value = high_value * 16 + low_value;
        if value > 0x7f {
          Result::Err(FormatError::of(
            FormatProblem::HexEscapeAscii,
            0,
            index,
          ))
        } else {
          Result::Ok(escaped_step(index + 4, 1, '\0'))
        }
      }
      Result::Err(error) => Result::Err(error),
    },
    Result::Err(error) => Result::Err(error),
  }
}

func scan_unicode_escape(text: *str, index: usize) -> Result<Step, FormatError> {
  if index + 2 >= text.len() || text.char_at(index + 2) != '{' {
    return Result::Err(FormatError::of(
      FormatProblem::UnicodeEscapeBrace,
      0,
      index,
    ));
  }
  let mut cursor = index + 3;
  let mut digits: usize = 0;
  let mut value: u32 = 0;
  while cursor < text.len() {
    let character = text.char_at(cursor);
    if character == '}' {
      break;
    }
    match hex_digit(character) {
      Result::Ok(digit) => {
        if digits == 6 {
          return Result::Err(FormatError::of(
            FormatProblem::UnicodeEscapeLength,
            0,
            index,
          ));
        }
        value = value * 16 + digit;
        digits += 1;
        cursor += 1;
      }
      Result::Err(error) => { return Result::Err(error); },
    }
  }
  if cursor >= text.len() || digits == 0 {
    return Result::Err(FormatError::of(
      FormatProblem::UnicodeEscapeDigits,
      0,
      index,
    ));
  }
  if value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff) {
    return Result::Err(FormatError::of(
      FormatProblem::UnicodeEscapeValue,
      0,
      index,
    ));
  }
  let width = cooked_width(value);
  Result::Ok(escaped_step(cursor + 1, width, '\0'))
}

func scan_continuation(text: *str, start: usize) -> Result<Step, FormatError> {
  let mut cursor = start;
  while cursor < text.len() {
    let character = text.char_at(cursor);
    if character == ' ' || character == '\t' || character == '\n' || character == '\r' {
      cursor += 1;
    } else {
      break;
    }
  }
  Result::Ok(Step {
    next: cursor,
    cooked: 0,
    value: '\n',
    escaped: true,
  })
}

func cooked_width(value: u32) -> usize {
  if value <= 0x7f {
    1
  } else if value <= 0x7ff {
    2
  } else if value <= 0xffff {
    3
  } else {
    4
  }
}

func hex_digit(value: char) -> Result<u32, FormatError> {
  if value >= '0' && value <= '9' {
    Result::Ok(value.to_u32() - '0'.to_u32())
  } else if value >= 'a' && value <= 'f' {
    Result::Ok(value.to_u32() - 'a'.to_u32() + 10)
  } else if value >= 'A' && value <= 'F' {
    Result::Ok(value.to_u32() - 'A'.to_u32() + 10)
  } else {
    Result::Err(FormatError::of(FormatProblem::HexDigit, 0, 0))
  }
}

/// Returns whether `value` can start a format selector name.
internal func is_name_start(value: char) -> bool {
  (value >= 'a' && value <= 'z')
    || (value >= 'A' && value <= 'Z')
    || value == '_'
}

/// Returns whether `value` can continue a format selector name.
internal func is_name_continue(value: char) -> bool {
  is_name_start(value) || (value >= '0' && value <= '9')
}

/// Returns whether `value` is a decimal digit.
internal func is_digit(value: char) -> bool {
  value >= '0' && value <= '9'
}

/// Returns whether `value` is a horizontal or centre alignment.
internal func is_align(value: char) -> bool {
  value == '<' || value == '>' || value == '^'
}
