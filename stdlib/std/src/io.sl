module io;

use core::fmt::Error;
use core::fmt::Message;
use core::fmt::write_message;
use core::io::Write;
use core::io::WriteError;
use core::result::Result;

public use core::io::Error;
public use core::io::ErrorKind;
public use core::io::FixedBuffer;
public use core::io::Write;
public use core::io::WriteError;

/// The number of bytes a standard-output writer buffers before flushing.
public const STDOUT_BUFFER: usize = 256;

extern "c" {
  func seal_write(fd: i32, data: *raw u8, length: usize) -> i32;
}

/// One buffered file-descriptor writer.
///
/// A failed flush poisons the writer: retrying could duplicate the bytes that
/// the runtime already transferred before the error, so every later operation
/// returns the same failure.
struct Buffered {
  fd: i32,
  bytes: [u8; 256],
  length: usize,
  failed: bool,
}

impl Buffered {
  func new(fd: i32) -> Buffered {
    Buffered {
      fd: fd,
      bytes: [0u8; 256],
      length: 0,
      failed: false,
    }
  }

  func write_buffered(self: *mut Buffered, bytes: *[u8]) -> Result<usize, WriteError> {
    if (*self).failed {
      return Result::Err(WriteError::Failed(-1));
    }
    if bytes.len() == 0 {
      return Result::Ok(0);
    }
    if bytes.len() >= STDOUT_BUFFER {
      self.flush_buffered()?;
      let result: Result<usize, WriteError> = match write_fd((*self).fd, bytes) {
        Result::Ok(_) => Result::Ok(bytes.len()),
        Result::Err(error) => {
          (*self).failed = true;
          Result::Err(error)
        }
      };
      return result;
    }
    if (*self).length + bytes.len() > STDOUT_BUFFER {
      self.flush_buffered()?;
    }
    let mut index: usize = 0;
    while index < bytes.len() {
      (*self).bytes[(*self).length + index] = bytes[index];
      index += 1;
    }
    (*self).length += bytes.len();
    Result::Ok(bytes.len())
  }

  func flush_buffered(self: *mut Buffered) -> Result<(), WriteError> {
    if (*self).failed {
      return Result::Err(WriteError::Failed(-1));
    }
    if (*self).length == 0 {
      return Result::Ok(());
    }
    let mut written: [u8; 256] = [0u8; 256];
    let mut index: usize = 0;
    while index < (*self).length {
      written[index] = (*self).bytes[index];
      index += 1;
    }
    match write_fd((*self).fd, &written[0..(*self).length]) {
      Result::Ok(_) => {
        (*self).length = 0;
        Result::Ok(())
      }
      Result::Err(error) => {
        (*self).failed = true;
        Result::Err(error)
      }
    }
  }
}

impl Write for Buffered {
  func write(self: *mut Buffered, bytes: *[u8]) -> Result<usize, WriteError> {
    self.write_buffered(bytes)
  }

  func flush(self: *mut Buffered) -> Result<(), WriteError> {
    self.flush_buffered()
  }
}

/// The standard-output writer.
public struct Stdout {
  sink: Buffered,
}

impl Stdout {
  /// Creates an empty buffered standard-output writer.
  public func new() -> Stdout {
    Stdout { sink: Buffered::new(1) }
  }
}

impl Write for Stdout {
  func write(self: *mut Stdout, bytes: *[u8]) -> Result<usize, WriteError> {
    (*self).sink.write_buffered(bytes)
  }

  func flush(self: *mut Stdout) -> Result<(), WriteError> {
    (*self).sink.flush_buffered()
  }
}

/// The standard-error writer.
public struct Stderr {
  sink: Buffered,
}

impl Stderr {
  /// Creates an empty buffered standard-error writer.
  public func new() -> Stderr {
    Stderr { sink: Buffered::new(2) }
  }
}

impl Write for Stderr {
  func write(self: *mut Stderr, bytes: *[u8]) -> Result<usize, WriteError> {
    (*self).sink.write_buffered(bytes)
  }

  func flush(self: *mut Stderr) -> Result<(), WriteError> {
    (*self).sink.flush_buffered()
  }
}

@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func print(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 1)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func println(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 2)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func eprint(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 3)
}

@supermacro(
  budget(steps = 20_000_000),
  signature(message: format?, args: expr*, fields: field*)
)
public func eprintln(input: Invocation) -> Outcome<Expr> {
  formatting::format_expansion(input, 4)
}

/// Writes `message` to standard output and flushes.
///
/// # Panics
///
/// Panics when formatting fails or the output cannot be written. The panic
/// reports the caller's source location.
@track_caller
public func print_message(message: *Message) {
  emit_message(1, message, false)
}

/// Writes `message` and a newline to standard output, then flushes.
///
/// # Panics
///
/// Panics when formatting fails or the output cannot be written. The panic
/// reports the caller's source location.
@track_caller
public func println_message(message: *Message) {
  emit_message(1, message, true)
}

/// Writes `message` to standard error and flushes.
///
/// # Panics
///
/// Panics when formatting fails or the output cannot be written. The panic
/// reports the caller's source location.
@track_caller
public func eprint_message(message: *Message) {
  emit_message(2, message, false)
}

/// Writes `message` and a newline to standard error, then flushes.
///
/// # Panics
///
/// Panics when formatting fails or the output cannot be written. The panic
/// reports the caller's source location.
@track_caller
public func eprintln_message(message: *Message) {
  emit_message(2, message, true)
}

@track_caller
func emit_message(fd: i32, message: *Message, newline: bool) {
  let mut sink = Buffered::new(fd);
  match write_message(&mut sink, message) {
    Result::Ok(_) => {}
    Result::Err(error) => panic_format(error),
  }
  if newline {
    match sink.write_text("\n") {
      Result::Ok(_) => {}
      Result::Err(error) => panic_write(error),
    }
  }
  match sink.flush() {
    Result::Ok(_) => {}
    Result::Err(error) => panic_write(error),
  }
}

/// Writes every byte of `bytes` to `fd`, propagating the runtime result.
func write_fd(fd: i32, bytes: *[u8]) -> Result<(), WriteError> {
  if bytes.len() == 0 {
    return Result::Ok(());
  }
  let raw = bytes as *raw [u8];
  let result = unsafe { seal_write(fd, raw.data() as *raw u8, raw.len()) };
  if result == 0 {
    Result::Ok(())
  } else {
    Result::Err(WriteError::Failed(result))
  }
}

@track_caller
func panic_format<T>(error: Error) -> T {
  match error {
    Error::WriteFailed => panic("failed to write formatted output"),
    Error::UnsupportedSpec => panic("format specification is not supported"),
    Error::JustificationTooLarge => panic("format justification is too large"),
  }
}

@track_caller
func panic_write<T>(error: WriteError) -> T {
  match error {
    WriteError::Overflow => panic("formatted output exceeded its buffer"),
    WriteError::Failed(_) => panic("failed to write formatted output"),
  }
}
