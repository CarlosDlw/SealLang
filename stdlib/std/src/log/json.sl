module log;

use core::fmt::Argument;
use core::fmt::Error;
use core::fmt::Formatter;
use core::fmt::Message;
use core::fmt::Scalar;
use core::fmt::Spec;
use core::fmt::write_argument;
use core::fmt::write_message_dyn;
use core::io::Write;
use core::io::WriteError;
use core::option::Option;
use core::result::Result;
use core::time::Timestamp;

/// Writes one JSON object per record.
///
/// The members are `level`, `target`, `file`, `line`, `column`, `timestamp`
/// when the record has one, `message`, and one member per named field. A
/// consumer can therefore parse a line with any JSON reader and recover the
/// structured event without a logging-specific format.
///
/// Field values keep their native JSON type when the presentation exposes one:
/// integers, unsigned integers, booleans, and finite floats are numbers, a char
/// is a one-character string, and everything else is rendered as a string. A
/// non-finite float has no JSON number, so it is written as the string `NaN`,
/// `inf`, or `-inf`. Radix presentations are strings because JSON has no other
/// number base.
///
/// A write failure is stored in `last_error` and the record is dropped; `log`
/// never panics.
public struct Json<W: Write> {
  sink: W,
  last_error: Option<Error>,
}

impl<W: Write> Json<W> {
  /// Creates a backend over `sink`.
  ///
  /// The backend renders timestamps, so `emit` reads the clock for it.
  public func new(sink: W) -> Json<W> {
    Json { sink: sink, last_error: Option::None }
  }

  /// Returns the last write failure, or `Option::None` when every record was
  /// written.
  public func last_error(self: *Json<W>) -> Option<Error> {
    (*self).last_error
  }

  /// Returns the wrapped writer, consuming the backend.
  public func into_sink(self: Json<W>) -> W {
    self.sink
  }
}

impl<W: Write> Logger for Json<W> {
  func wants_time(self: *Json<W>) -> bool {
    true
  }

  func log(self: *mut Json<W>, record: *Record) {
    let sink: *mut dyn Write = &mut (*self).sink;
    match write_object(sink, record) {
      Result::Ok(_) => {}
      Result::Err(error) => {
        (*self).last_error = Option::Some(error);
      }
    }
  }
}

/// Writes one record as a JSON object followed by a newline.
func write_object(sink: *mut dyn Write, record: *Record) -> Result<(), Error> {
  write_literal_json(sink, "{\"level\":")?;
  write_json_string(sink, (*record).level.name())?;
  write_literal_json(sink, ",\"target\":")?;
  write_json_string(sink, (*record).target)?;
  write_literal_json(sink, ",\"file\":")?;
  write_json_string(sink, (*record).location.file)?;
  write_literal_json(sink, ",\"line\":")?;
  write_json_unsigned(sink, (*record).location.line as u128)?;
  write_literal_json(sink, ",\"column\":")?;
  write_json_unsigned(sink, (*record).location.column as u128)?;
  write_json_timestamp(sink, (*record).timestamp)?;
  write_literal_json(sink, ",\"message\":")?;
  write_json_message(sink, &(*record).message)?;

  let fields = (*record).fields;
  let message = &(*record).message;
  let mut index: usize = 0;
  while index < fields.len() {
    let field = &fields[index];
    write_literal_json(sink, ",")?;
    write_json_string(sink, field.name(message))?;
    write_literal_json(sink, ":")?;
    write_json_value(sink, (*field).value)?;
    index += 1;
  }

  write_literal_json(sink, "}\n")?;
  match sink.flush() {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Writes the timestamp member, or nothing when the record has none.
func write_json_timestamp(
  sink: *mut dyn Write,
  timestamp: Option<Timestamp>,
) -> Result<(), Error> {
  match timestamp {
    Option::Some(value) => {
      write_literal_json(sink, ",\"timestamp\":\"")?;
      match value.write_iso8601(sink) {
        Result::Ok(_) => write_literal_json(sink, "\""),
        Result::Err(_) => Result::Err(Error::WriteFailed),
      }
    }
    Option::None => Result::Ok(()),
  }
}

/// Writes literal JSON punctuation, mapping a sink failure.
func write_literal_json(sink: *mut dyn Write, text: *str) -> Result<(), Error> {
  match sink.write_text(text) {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Writes `text` as a JSON string with every reserved byte escaped.
func write_json_string(sink: *mut dyn Write, text: *str) -> Result<(), Error> {
  write_literal_json(sink, "\"")?;
  let mut escape = JsonString { sink: sink };
  let adapter: *mut dyn Write = &mut escape;
  match adapter.write_all(text.as_bytes()) {
    Result::Ok(_) => write_literal_json(sink, "\""),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Writes the message with its holes rendered, as one JSON string.
func write_json_message(sink: *mut dyn Write, message: *Message) -> Result<(), Error> {
  write_literal_json(sink, "\"")?;
  let mut escape = JsonString { sink: sink };
  let adapter: *mut dyn Write = &mut escape;
  match write_message_dyn(adapter, message) {
    Result::Ok(_) => write_literal_json(sink, "\""),
    Result::Err(error) => Result::Err(error),
  }
}

/// Writes one field value with its native JSON type when it has one.
func write_json_value(sink: *mut dyn Write, argument: Argument) -> Result<(), Error> {
  if is_native(&argument) {
    match argument.scalar() {
      Option::Some(value) => write_json_scalar(sink, value),
      Option::None => write_json_rendered(sink, argument),
    }
  } else {
    write_json_rendered(sink, argument)
  }
}

/// Reports whether the representation stands for the value itself.
///
/// The human and developer presentations read the value; a radix presentation
/// is a textual rendering of a number, which JSON cannot express as a number.
func is_native(argument: *Argument) -> bool {
  match argument {
    Argument::Human(_) => true,
    Argument::Developer(_) => true,
    _ => false,
  }
}

/// Writes one native scalar as a JSON value.
func write_json_scalar(sink: *mut dyn Write, value: Scalar) -> Result<(), Error> {
  match value {
    Scalar::Int(number) => write_json_signed(sink, number),
    Scalar::Uint(number) => write_json_unsigned(sink, number),
    Scalar::Bool(flag) => {
      if flag {
        write_literal_json(sink, "true")
      } else {
        write_literal_json(sink, "false")
      }
    }
    Scalar::Float(number) => write_json_float(sink, number),
    Scalar::Char(character) => write_json_char(sink, character),
  }
}

/// Writes one value through its presentation, as a JSON string.
func write_json_rendered(sink: *mut dyn Write, argument: Argument) -> Result<(), Error> {
  write_literal_json(sink, "\"")?;
  let mut escape = JsonString { sink: sink };
  let adapter: *mut dyn Write = &mut escape;
  match write_argument(adapter, argument, Spec::default()) {
    Result::Ok(_) => write_literal_json(sink, "\""),
    Result::Err(error) => Result::Err(error),
  }
}

/// Writes a signed integer as a JSON number.
func write_json_signed(sink: *mut dyn Write, value: i128) -> Result<(), Error> {
  let mut formatter = Formatter::new(sink);
  formatter.integer(value, 128)
}

/// Writes an unsigned integer as a JSON number.
func write_json_unsigned(sink: *mut dyn Write, value: u128) -> Result<(), Error> {
  let mut formatter = Formatter::new(sink);
  formatter.unsigned(value, 128)
}

/// Writes a float as a JSON number, or as a string when it has no number.
///
/// JSON has no `NaN` or infinity, so those values keep their Rust spelling as
/// strings instead of turning into a member a strict parser rejects.
func write_json_float(sink: *mut dyn Write, value: f64) -> Result<(), Error> {
  let bits = value.to_bits();
  let exponent = (bits >> 52u64) & 0x7ffu64;
  if exponent != 0x7ffu64 {
    let mut formatter = Formatter::new(sink);
    let argument = Argument::developer(&value);
    formatter.set_spec(Spec::default());
    argument.write(&mut formatter)
  } else if (bits & 0x000f_ffff_ffff_ffffu64) != 0u64 {
    write_json_string(sink, "NaN")
  } else if (bits >> 63u64) == 1u64 {
    write_json_string(sink, "-inf")
  } else {
    write_json_string(sink, "inf")
  }
}

/// Writes one char as a JSON string.
func write_json_char(sink: *mut dyn Write, character: char) -> Result<(), Error> {
  write_literal_json(sink, "\"")?;
  let mut escape = JsonString { sink: sink };
  let adapter: *mut dyn Write = &mut escape;
  let mut formatter = Formatter::new(adapter);
  match formatter.character(character) {
    Result::Ok(_) => write_literal_json(sink, "\""),
    Result::Err(error) => Result::Err(error),
  }
}

/// Writes one byte as a lowercase hexadecimal digit.
func write_json_hex_digit(sink: *mut dyn Write, value: u8) -> Result<(), WriteError> {
  let zero = '0'.to_u32() as u8;
  let letter = 'a'.to_u32() as u8;
  let digit = if value < 10u8 {
    zero + value
  } else {
    letter + (value - 10u8)
  };
  let single: [u8; 1] = [digit];
  sink.write_all(&single[..])
}

/// A writer that escapes the bytes a JSON string cannot contain raw.
///
/// Everything outside the reserved set passes through unchanged, including the
/// bytes of a multi-byte UTF-8 scalar: JSON strings are UTF-8 text, so only the
/// quote, the backslash, and the control characters need an escape.
struct JsonString {
  sink: *mut dyn Write,
}

impl Write for JsonString {
  func write(self: *mut JsonString, bytes: *[u8]) -> Result<usize, WriteError> {
    let sink = (*self).sink;
    let mut index: usize = 0;
    while index < bytes.len() {
      let byte = bytes[index];
      if byte == '"'.to_u32() as u8 {
        sink.write_text("\\\"")?;
      } else if byte == '\\'.to_u32() as u8 {
        sink.write_text("\\\\")?;
      } else if byte == '\n'.to_u32() as u8 {
        sink.write_text("\\n")?;
      } else if byte == '\r'.to_u32() as u8 {
        sink.write_text("\\r")?;
      } else if byte == '\t'.to_u32() as u8 {
        sink.write_text("\\t")?;
      } else if byte == 0x08u8 {
        sink.write_text("\\b")?;
      } else if byte == 0x0cu8 {
        sink.write_text("\\f")?;
      } else if byte < 0x20u8 || byte == 0x7fu8 {
        sink.write_text("\\u00")?;
        write_json_hex_digit(sink, byte >> 4)?;
        write_json_hex_digit(sink, byte & 0x0fu8)?;
      } else {
        let single: [u8; 1] = [byte];
        sink.write_all(&single[..])?;
      }
      index += 1;
    }
    Result::Ok(bytes.len())
  }
}
