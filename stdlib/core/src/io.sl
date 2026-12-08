module io;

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
