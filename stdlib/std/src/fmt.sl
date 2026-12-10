module fmt;

use core::fmt::*;
use core::io::Write;
use core::io::WriteError;
use core::option::Option;
use core::result::Result;
use core::str::from_utf8;
use supermacro::DeriveInput;
use supermacro::Items;
use supermacro::Outcome;
use string::String;
use vec::Vec;

public use core::fmt::Align;
public use core::fmt::Argument;
public use core::fmt::Binary;
public use core::fmt::Developer;
public use core::fmt::Error;
public use core::fmt::Field;
public use core::fmt::Format;
public use core::fmt::Formatter;
public use core::fmt::Hole;
public use core::fmt::Human;
public use core::fmt::LowerExp;
public use core::fmt::LowerHex;
public use core::fmt::MAX_DEPTH;
public use core::fmt::MAX_JUSTIFICATION;
public use core::fmt::Message;
public use core::fmt::Octal;
public use core::fmt::Presentation;
public use core::fmt::PresentationTag;
public use core::fmt::Scalar;
public use core::fmt::Sign;
public use core::fmt::Spec;
public use core::fmt::UpperExp;
public use core::fmt::UpperHex;
public use core::fmt::ValueKind;
public use core::fmt::write_message;
public use core::fmt::write_message_dyn;

/// A sink that appends formatted text to one owned string.
///
/// The sink is private: formatting to a `String` is exposed through
/// `format_message` and `ToString`, which own the single allocation.
struct StringSink {
  text: String,
  failed: bool,
}

impl StringSink {
  func new(capacity: usize) -> StringSink {
    StringSink {
      text: String::with_capacity(capacity),
      failed: false,
    }
  }

  func finish(self: StringSink) -> String {
    self.text
  }
}

impl Write for StringSink {
  func write(self: *mut StringSink, bytes: *[u8]) -> Result<usize, WriteError> {
    if (*self).failed {
      return Result::Err(WriteError::Failed(-1));
    }
    match from_utf8(bytes) {
      Option::Some(text) => {
        (*self).text.push_str(text);
        Result::Ok(bytes.len())
      }
      Option::None => {
        (*self).failed = true;
        Result::Err(WriteError::Failed(1))
      }
    }
  }
}

/// Formats a message into one newly allocated string.
///
/// The literal's byte length is reserved up front. A value that formats wider
/// than that reservation grows the same string; no intermediate string is
/// created.
///
/// # Panics
///
/// Panics when the message contains an unsupported specification or exceeds
/// the justification limit. Allocation failure follows `String`'s panic
/// contract. The panic reports the caller's source location.
@track_caller
public func format_message(message: *Message) -> String {
  let mut sink = StringSink::new((*message).literal.len());
  match write_message(&mut sink, message) {
    Result::Ok(_) => sink.finish(),
    Result::Err(error) => panic_format(error),
  }
}

/// Writes a message and a newline to one caller-owned sink.
///
/// This is the implementation helper of `writeln!`: the macro evaluates its
/// sink once and this function forwards the same visit to the sink.
public func write_message_newline<W: Write>(
  sink: *mut W,
  message: *Message,
) -> Result<(), Error> {
  match write_message(sink, message) {
    Result::Ok(_) => {}
    Result::Err(error) => {
      return Result::Err(error);
    }
  }
  match sink.write_text("\n") {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Derives the developer presentation of a struct or an enum.
///
/// The emitted implementation renders the declaration the way a person would
/// write it by hand: fields in declaration order under the type's own name, and
/// the active variant under the variant's name. `Structure` and its tuple
/// counterpart own the layout, so a derived implementation and a manual one
/// produce identical text, alternate layout included.
///
/// ```seal
/// use std::fmt::Developer;
///
/// @derive(Developer)
/// struct Point {
///   x: i32,
///   y: i32,
/// }
/// ```
///
/// A union is refused: reading a field that was never written is undefined, so a
/// union writes its own implementation. `Human` is never derived, because human
/// text is a domain decision.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Developer(input: DeriveInput) -> Outcome<Items> {
  fmt::developer::derive(input)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func format(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 0)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(sink: expr, message: format?, args: expr*, fields: field*)
)
public func write(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 5)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(sink: expr, message: format?, args: expr*, fields: field*)
)
public func writeln(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 6)
}

/// Converts a human-formatted value into an owned string.
///
/// This is the formatting counterpart of `ToString` in other standard
/// libraries: one value, the default specification, one string.
public trait ToString {
  /// Returns the human presentation of `self`.
  func to_string(self: *Self) -> String;
}

impl<T: Format<Human>> ToString for T {
  func to_string(self: *T) -> String {
    let mut sink = StringSink::new(0);
    let mut formatter = Formatter::new(&mut sink);
    match (*self).fmt(&mut formatter) {
      Result::Ok(_) => match formatter.finish() {
        Result::Ok(_) => sink.finish(),
        Result::Err(error) => panic_format(error),
      },
      Result::Err(error) => panic_format(error),
    }
  }
}

impl Format<Human> for String {
  func fmt(self: *String, f: *mut Formatter) -> Result<(), Error> {
    let text = (*self).as_str();
    Argument::human(&text).write(f)
  }

  func supports(self: *String, spec: Spec) -> bool {
    let text = (*self).as_str();
    Argument::human(&text).supports(spec)
  }

  func kind(self: *String) -> ValueKind {
    let text = (*self).as_str();
    Argument::human(&text).kind()
  }

  func scalar(self: *String) -> Option<Scalar> {
    let text = (*self).as_str();
    Argument::human(&text).scalar()
  }
}

impl Format<Developer> for String {
  func fmt(self: *String, f: *mut Formatter) -> Result<(), Error> {
    let text = (*self).as_str();
    Argument::developer(&text).write(f)
  }

  func supports(self: *String, spec: Spec) -> bool {
    let text = (*self).as_str();
    Argument::developer(&text).supports(spec)
  }

  func kind(self: *String) -> ValueKind {
    let text = (*self).as_str();
    Argument::developer(&text).kind()
  }

  func scalar(self: *String) -> Option<Scalar> {
    let text = (*self).as_str();
    Argument::developer(&text).scalar()
  }
}

impl<T: Format<Human>> Format<Human> for Vec<T> {
  func fmt(self: *Vec<T>, f: *mut Formatter) -> Result<(), Error> {
    let items = (*self).as_slice();
    Argument::human(&items).write(f)
  }

  func supports(self: *Vec<T>, spec: Spec) -> bool {
    let items = (*self).as_slice();
    Argument::human(&items).supports(spec)
  }

  func kind(self: *Vec<T>) -> ValueKind {
    let items = (*self).as_slice();
    Argument::human(&items).kind()
  }

  func scalar(self: *Vec<T>) -> Option<Scalar> {
    let items = (*self).as_slice();
    Argument::human(&items).scalar()
  }
}

impl<T: Format<Developer>> Format<Developer> for Vec<T> {
  func fmt(self: *Vec<T>, f: *mut Formatter) -> Result<(), Error> {
    let items = (*self).as_slice();
    Argument::developer(&items).write(f)
  }

  func supports(self: *Vec<T>, spec: Spec) -> bool {
    let items = (*self).as_slice();
    Argument::developer(&items).supports(spec)
  }

  func kind(self: *Vec<T>) -> ValueKind {
    let items = (*self).as_slice();
    Argument::developer(&items).kind()
  }

  func scalar(self: *Vec<T>) -> Option<Scalar> {
    let items = (*self).as_slice();
    Argument::developer(&items).scalar()
  }
}

/// Reports a formatting failure as a caller-facing panic.
@track_caller
func panic_format<T>(error: Error) -> T {
  match error {
    Error::WriteFailed => panic("failed to write formatted output"),
    Error::UnsupportedSpec => panic("format specification is not supported"),
    Error::JustificationTooLarge => panic("format justification is too large"),
  }
}
