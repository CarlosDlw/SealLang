module io;

use clone::Clone;
use cmp::Eq;
use cmp::PartialEq;
use fmt::Developer;
use fmt::Error as FmtError;
use fmt::Format;
use fmt::Formatter;
use fmt::Human;
use fmt::Sign;
use fmt::Spec;
use option::Option;
use result::Result;
use str::from_utf8;

/// The reason a writer did not accept every byte of a request.
///
/// `Overflow` is reported by a fixed-capacity sink. `Failed` carries an
/// implementation-defined code and leaves the exact cause with the concrete
/// sink that produced it.
public enum WriteError {
  /// The sink has no room for the requested bytes.
  Overflow,
  /// The sink rejected the operation with its own code.
  Failed(i32),
}

impl Copy for WriteError {}

/// A stable category for an I/O failure.
///
/// The kind is an opaque value with associated constants rather than an enum,
/// so a later version can add a category without breaking existing exhaustive
/// matches. `code()` returns the stable numeric value used at the runtime
/// boundary. `Other` is the only catch-all: a caller that needs the platform's
/// exact reason reads `Error::raw_os_error`.
public struct ErrorKind {
  code: u16,
}

impl Copy for ErrorKind {}

impl Clone for ErrorKind {
  func clone(self: *ErrorKind) -> ErrorKind {
    ErrorKind { code: (*self).code }
  }
}

impl PartialEq for ErrorKind {
  func eq(self: *ErrorKind, other: *ErrorKind) -> bool {
    (*self).code == (*other).code
  }
}

impl Eq for ErrorKind {}

impl ErrorKind {
  /// The requested path or object does not exist.
  const NOT_FOUND: ErrorKind = ErrorKind { code: 1 };
  /// The operating system denied access.
  const PERMISSION_DENIED: ErrorKind = ErrorKind { code: 2 };
  /// An object with that name already exists.
  const ALREADY_EXISTS: ErrorKind = ErrorKind { code: 3 };
  /// The request or path is malformed.
  const INVALID_INPUT: ErrorKind = ErrorKind { code: 4 };
  /// The bytes cannot be interpreted as the requested form.
  const INVALID_DATA: ErrorKind = ErrorKind { code: 5 };
  /// The operation was interrupted before it completed.
  const INTERRUPTED: ErrorKind = ErrorKind { code: 6 };
  /// A read ended before the requested number of bytes arrived.
  const UNEXPECTED_EOF: ErrorKind = ErrorKind { code: 7 };
  /// The operation would block, or the object is busy.
  const WOULD_BLOCK: ErrorKind = ErrorKind { code: 8 };
  /// A writer accepted zero bytes for a non-empty request.
  const WRITE_ZERO: ErrorKind = ErrorKind { code: 9 };
  /// A directory still contains entries.
  const DIRECTORY_NOT_EMPTY: ErrorKind = ErrorKind { code: 10 };
  /// The path names a directory where a file was required.
  const IS_DIRECTORY: ErrorKind = ErrorKind { code: 11 };
  /// The path names a non-directory where a directory was required.
  const NOT_DIRECTORY: ErrorKind = ErrorKind { code: 12 };
  /// Source and destination are on different devices.
  const CROSSES_DEVICES: ErrorKind = ErrorKind { code: 13 };
  /// The file system or object is read-only.
  const READ_ONLY: ErrorKind = ErrorKind { code: 14 };
  /// The file system has no room for the request.
  const STORAGE_FULL: ErrorKind = ErrorKind { code: 15 };
  /// The value is too large for the file representation.
  const FILE_TOO_LARGE: ErrorKind = ErrorKind { code: 16 };
  /// The operation is not supported by this platform or file system.
  const UNSUPPORTED: ErrorKind = ErrorKind { code: 17 };
  /// Any failure without a more specific stable category.
  const OTHER: ErrorKind = ErrorKind { code: 18 };
  /// The allocator could not provide memory for a buffer.
  const OUT_OF_MEMORY: ErrorKind = ErrorKind { code: 19 };

  /// Returns the stable numeric code.
  public func code(self: *ErrorKind) -> u16 {
    (*self).code
  }

  /// Returns a short static description of the category.
  public func message(self: *ErrorKind) -> *str {
    match (*self).code {
      1 => "not found",
      2 => "permission denied",
      3 => "already exists",
      4 => "invalid input",
      5 => "invalid data",
      6 => "interrupted",
      7 => "unexpected end of file",
      8 => "would block",
      9 => "write made no progress",
      10 => "directory not empty",
      11 => "is a directory",
      12 => "not a directory",
      13 => "crosses devices",
      14 => "read-only file system",
      15 => "storage full",
      16 => "file too large",
      17 => "unsupported",
      18 => "I/O error",
      19 => "out of memory",
      _ => "I/O error",
    }
  }

  /// Maps a runtime status code to a kind. Unknown codes become `OTHER`.
  internal func from_status(status: i32) -> ErrorKind {
    if status >= 1 && status <= 19 {
      ErrorKind { code: status as u16 }
    } else {
      ErrorKind::OTHER
    }
  }
}

func error_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

impl Format<Human> for ErrorKind {
  func fmt(self: *ErrorKind, f: *mut Formatter) -> Result<(), FmtError> {
    f.text((*self).message())
  }

  func supports(self: *ErrorKind, spec: Spec) -> bool {
    error_supports(spec)
  }
}

impl Format<Developer> for ErrorKind {
  func fmt(self: *ErrorKind, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("ErrorKind(")?;
    f.unsigned(self.code() as u128, 16usize)?;
    f.text(", ")?;
    f.debug_text((*self).message())?;
    f.text(")")
  }

  func supports(self: *ErrorKind, spec: Spec) -> bool {
    error_supports(spec)
  }
}

/// An I/O failure: a stable kind, an optional raw OS code, and static text.
///
/// The value is `Copy` and owns no allocation. `message` is a static
/// description of the kind unless the caller supplies one with `new`.
public struct Error {
  kind: ErrorKind,
  raw: Option<i32>,
  message: *str,
}

impl Copy for Error {}

impl Error {
  /// Builds an error with the default message for `kind`.
  public func from_kind(kind: ErrorKind) -> Error {
    Error { kind: kind, raw: Option::None, message: kind.message() }
  }

  /// Builds an error with a raw OS code and the default message for `kind`.
  public func from_raw(kind: ErrorKind, raw_os: i32) -> Error {
    Error {
      kind: kind,
      raw: Option::Some(raw_os),
      message: kind.message(),
    }
  }

  /// Builds an error with a caller-supplied static message.
  public func new(kind: ErrorKind, message: *str) -> Error {
    Error { kind: kind, raw: Option::None, message: message }
  }

  /// Maps a runtime status and raw OS code to an error.
  internal func from_status(status: i32, raw_os: i32) -> Error {
    let kind = ErrorKind::from_status(status);
    Error {
      kind: kind,
      raw: Option::Some(raw_os),
      message: kind.message(),
    }
  }

  /// Returns the stable category.
  public func kind(self: *Error) -> ErrorKind {
    (*self).kind
  }

  /// Returns the raw operating-system error when the runtime supplied one.
  public func raw_os_error(self: *Error) -> Option<i32> {
    (*self).raw
  }

  /// Returns the static human description.
  public func message(self: *Error) -> *str {
    (*self).message
  }

  /// Converts the failure for the formatting writer protocol.
  public func write_error(self: *Error) -> WriteError {
    match (*self).raw {
      Option::Some(code) => WriteError::Failed(code),
      Option::None => WriteError::Failed((*self).kind.code() as i32),
    }
  }
}

impl Format<Human> for Error {
  func fmt(self: *Error, f: *mut Formatter) -> Result<(), FmtError> {
    f.text((*self).message)
  }

  func supports(self: *Error, spec: Spec) -> bool {
    error_supports(spec)
  }
}

impl Format<Developer> for Error {
  func fmt(self: *Error, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("Error(")?;
    f.debug_text((*self).message)?;
    f.text(")")
  }

  func supports(self: *Error, spec: Spec) -> bool {
    error_supports(spec)
  }
}

impl convert::From<ErrorKind> for Error {
  /// Builds an error with the default message for `kind`.
  func from(value: ErrorKind) -> Error {
    Error::from_kind(value)
  }
}

impl<'a> error::Error<'a> for Error {}

/// A byte sink.
///
/// Writers are synchronous and single-threaded. `write` may accept fewer bytes
/// than requested; a writer that returns `Ok(0)` for a non-empty request cannot
/// make progress and is reported as a failure by `write_all`.
public trait Write {
  /// Writes up to `bytes.len()` bytes and returns how many were accepted.
  func write(self: *mut Self, bytes: *[u8]) -> Result<usize, WriteError>;

  /// Writes every byte, retrying short writes.
  func write_all(self: *mut Self, bytes: *[u8]) -> Result<(), WriteError> {
    let mut offset: usize = 0;
    while offset < bytes.len() {
      let result = self.write(tail(bytes, offset));
      match &result {
        Result::Ok(written) => {
          if written == 0 {
            return Result::Err(WriteError::Failed(0));
          }
          offset += written;
        }
        Result::Err(error) => {
          return Result::Err(error);
        }
      }
    }
    Result::Ok(())
  }

  /// Writes the UTF-8 bytes of `text`.
  func write_text(self: *mut Self, text: *str) -> Result<(), WriteError> {
    self.write_all(text.as_bytes())
  }

  /// Flushes buffered bytes. The default writer has no buffer.
  func flush(self: *mut Self) -> Result<(), WriteError> {
    Result::Ok(())
  }
}

/// Forwards the writer protocol through a pointer to a writer.
///
/// This lets a caller keep a sink by value and pass `&mut sink` to code that
/// expects `*mut W`, without an adapter allocation.
impl<W: Write + ?Sized> Write for *mut W {
  func write(self: *mut *mut W, bytes: *[u8]) -> Result<usize, WriteError> {
    let target = *self;
    target.write(bytes)
  }

  func write_all(self: *mut *mut W, bytes: *[u8]) -> Result<(), WriteError> {
    let target = *self;
    target.write_all(bytes)
  }

  func write_text(self: *mut *mut W, text: *str) -> Result<(), WriteError> {
    let target = *self;
    target.write_text(text)
  }

  func flush(self: *mut *mut W) -> Result<(), WriteError> {
    let target = *self;
    target.flush()
  }
}

/// A writer over caller-owned byte storage.
///
/// The buffer never allocates and never writes past its storage. A request that
/// does not fit fails with `WriteError::Overflow` and leaves the accepted bytes
/// unchanged. `as_str` validates the accepted bytes because a caller can write
/// arbitrary bytes through `Write`.
public struct FixedBuffer {
  storage: *mut [u8],
  length: usize,
}

impl FixedBuffer {
  /// Creates an empty writer over `storage`.
  public func new(storage: *mut [u8]) -> FixedBuffer {
    FixedBuffer { storage: storage, length: 0 }
  }

  /// Returns the number of accepted bytes.
  public func len(self: *FixedBuffer) -> usize {
    (*self).length
  }

  /// Reports whether no byte has been accepted.
  public func is_empty(self: *FixedBuffer) -> bool {
    (*self).length == 0
  }

  /// Returns the accepted bytes.
  public func as_bytes(self: *FixedBuffer) -> *[u8] {
    &(*self).storage[0..(*self).length]
  }

  /// Returns the accepted bytes as UTF-8, or `Option::None` when a direct
  /// `write` stored malformed bytes.
  public func as_str(self: *FixedBuffer) -> Option<*str> {
    from_utf8(self.as_bytes())
  }

  /// Discards every accepted byte without changing the storage.
  public func clear(self: *mut FixedBuffer) {
    (*self).length = 0;
  }
}

impl Write for FixedBuffer {
  func write(self: *mut FixedBuffer, bytes: *[u8]) -> Result<usize, WriteError> {
    let length = (*self).length;
    let capacity = (*self).storage.len();
    if bytes.len() > capacity - length {
      return Result::Err(WriteError::Overflow);
    }
    let mut index: usize = 0;
    while index < bytes.len() {
      (*self).storage[length + index] = bytes[index];
      index += 1;
    }
    (*self).length = length + bytes.len();
    Result::Ok(bytes.len())
  }
}

/// Returns the unconsumed suffix of `bytes` without copying.
///
/// The caller must keep `bytes` alive for the whole use of the returned view.
func tail(bytes: *[u8], start: usize) -> *[u8] {
  let raw = bytes as *raw [u8];
  unsafe { raw_view(raw.data().add(start).with_len(bytes.len() - start)) }
}
