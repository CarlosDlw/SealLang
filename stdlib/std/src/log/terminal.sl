module log;

use core::fmt::Argument;
use core::fmt::Error;
use core::fmt::Message;
use core::fmt::Spec;
use core::fmt::write_argument;
use core::io::Write;
use core::io::WriteError;
use core::option::Option;
use core::result::Result;
use core::time::Timestamp;

/// Writes one human-readable line per record.
///
/// The shape is `TIMESTAMP LEVEL target: message key=value ...` followed by a
/// newline. The timestamp is omitted when the record has none, which happens
/// when the backend was built without timestamps.
///
/// Argument values are escaped so untrusted data cannot split the line or emit
/// terminal control sequences: control bytes become `\n`, `\r`, `\t`, or
/// `\xNN`, and a backslash becomes `\\`. Literal text is source text and is
/// written as written.
///
/// A write failure is stored in `last_error` and the record is dropped; `log`
/// never panics.
public struct Terminal<W: Write> {
  sink: W,
  timestamps: bool,
  last_error: Option<Error>,
}

impl<W: Write> Terminal<W> {
  /// Creates a backend that prefixes each line with the record's timestamp.
  public func new(sink: W) -> Terminal<W> {
    Terminal {
      sink: sink,
      timestamps: true,
      last_error: Option::None,
    }
  }

  /// Creates a backend that writes no timestamp.
  ///
  /// The clock is never read for this backend, because it reports that it does
  /// not want time.
  public func new_without_timestamps(sink: W) -> Terminal<W> {
    Terminal {
      sink: sink,
      timestamps: false,
      last_error: Option::None,
    }
  }

  /// Returns the last write failure, or `Option::None` when every record was
  /// written.
  public func last_error(self: *Terminal<W>) -> Option<Error> {
    (*self).last_error
  }

  /// Returns the wrapped writer, consuming the backend.
  public func into_sink(self: Terminal<W>) -> W {
    self.sink
  }
}

impl<W: Write> Logger for Terminal<W> {
  func wants_time(self: *Terminal<W>) -> bool {
    (*self).timestamps
  }

  func log(self: *mut Terminal<W>, record: *Record) {
    let sink: *mut dyn Write = &mut (*self).sink;
    match write_line(sink, record) {
      Result::Ok(_) => {}
      Result::Err(error) => {
        (*self).last_error = Option::Some(error);
      }
    }
  }
}

/// Writes one record as a line and flushes the sink.
func write_line(sink: *mut dyn Write, record: *Record) -> Result<(), Error> {
  write_timestamp(sink, (*record).timestamp)?;
  write_literal(sink, (*record).level.label())?;
  write_literal(sink, " ")?;
  write_literal(sink, (*record).target)?;
  write_literal(sink, ": ")?;
  write_escaped_message(sink, &(*record).message)?;

  let fields = (*record).fields;
  let message = &(*record).message;
  let mut index: usize = 0;
  while index < fields.len() {
    let field = &fields[index];
    write_literal(sink, " ")?;
    write_literal(sink, field.name(message))?;
    write_literal(sink, "=")?;
    write_escaped_value(sink, (*field).value)?;
    index += 1;
  }

  write_literal(sink, "\n")?;
  match sink.flush() {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Writes the timestamp and its separator, or nothing when it is absent.
func write_timestamp(sink: *mut dyn Write, timestamp: Option<Timestamp>) -> Result<(), Error> {
  match timestamp {
    Option::Some(value) => match value.write_iso8601(sink) {
      Result::Ok(_) => write_literal(sink, " "),
      Result::Err(_) => Result::Err(Error::WriteFailed),
    },
    Option::None => Result::Ok(()),
  }
}

/// Writes the message's literal text and escaped argument values.
func write_escaped_message(sink: *mut dyn Write, message: *Message) -> Result<(), Error> {
  let literal = (*message).literal;
  let holes = (*message).holes;
  let mut cursor: usize = 0;
  let mut index: usize = 0;
  while index < holes.len() {
    let hole = &holes[index];
    write_literal(sink, literal.slice(cursor, (*hole).start))?;
    write_escaped_value_with(
      sink,
      message.argument((*hole).argument),
      (*hole).spec.copy(),
    )?;
    cursor = (*hole).end;
    index += 1;
  }
  write_literal(sink, literal.slice(cursor, literal.len()))
}

/// Writes literal source text, mapping a sink failure to a formatting error.
func write_literal(sink: *mut dyn Write, text: *str) -> Result<(), Error> {
  match sink.write_text(text) {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(_) => Result::Err(Error::WriteFailed),
  }
}

/// Writes one value with the default specification, escaped.
func write_escaped_value(sink: *mut dyn Write, argument: Argument) -> Result<(), Error> {
  write_escaped_value_with(sink, argument, Spec::default())
}

/// Writes one value with `spec` applied, escaped.
func write_escaped_value_with(
  sink: *mut dyn Write,
  argument: Argument,
  spec: Spec,
) -> Result<(), Error> {
  let mut sanitize = Sanitize { sink: sink };
  let adapter: *mut dyn Write = &mut sanitize;
  write_argument(adapter, argument, spec)
}

/// A writer that escapes control bytes before forwarding them.
///
/// The sink is the record's own writer, so escaping happens in the write path:
/// no buffer, no allocation, and a long value is never truncated.
struct Sanitize {
  sink: *mut dyn Write,
}

impl Write for Sanitize {
  func write(self: *mut Sanitize, bytes: *[u8]) -> Result<usize, WriteError> {
    let sink = (*self).sink;
    let mut index: usize = 0;
    while index < bytes.len() {
      let byte = bytes[index];
      if byte == '\\'.to_u32() as u8 {
        sink.write_text("\\\\")?;
      } else if byte == '\n'.to_u32() as u8 {
        sink.write_text("\\n")?;
      } else if byte == '\r'.to_u32() as u8 {
        sink.write_text("\\r")?;
      } else if byte == '\t'.to_u32() as u8 {
        sink.write_text("\\t")?;
      } else if byte < 0x20u8 || byte == 0x7fu8 {
        sink.write_text("\\x")?;
        write_hex_digit(sink, byte >> 4)?;
        write_hex_digit(sink, byte & 0x0fu8)?;
      } else {
        let single: [u8; 1] = [byte];
        sink.write_all(&single[..])?;
      }
      index += 1;
    }
    Result::Ok(bytes.len())
  }
}

/// Writes one lowercase hexadecimal digit.
func write_hex_digit(sink: *mut dyn Write, value: u8) -> Result<(), WriteError> {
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
