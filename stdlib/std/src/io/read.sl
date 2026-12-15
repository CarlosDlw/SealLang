//! The byte-source contract and its convenience readers.

module io;

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use core::str::from_utf8;
use string::String;
use vec::Vec;

/// A byte source.
///
/// `read` may fill fewer bytes than requested; `Result::Ok(0)` for a non-empty
/// request means end of file. The default methods retry interrupted reads and
/// report short data explicitly.
public trait Read {
  /// Reads up to `buffer.len()` bytes into `buffer` and returns the count.
  func read(self: *mut Self, buffer: *mut [u8]) -> Result<usize, Error>;

  /// Appends bytes until end of file and returns how many bytes were appended.
  ///
  /// Interrupted reads are retried. The destination keeps the bytes read
  /// before a later error.
  func read_to_end(self: *mut Self, output: *mut Vec<u8>) -> Result<usize, Error> {
    let mut total = 0usize;
    let mut finished = false;
    while !finished {
      match (*output).try_reserve(4096usize) {
        Result::Ok(_) => {}
        Result::Err(_) => {
          return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
        }
      }
      let length = (*output).len();
      let capacity = (*output).capacity();
      let spare = capacity - length;
      // The spare region is live allocation storage owned by `output`; `read`
      // writes at most `spare` bytes and the length is raised only after that
      // count is known.
      let target: *mut [u8] =
        unsafe { raw_view((*output).as_mut_ptr().add(length).with_len(spare)) };
      let result = self.read(target);
      match result {
        Result::Ok(count) => {
          if count == 0 {
            finished = true;
          } else if count > spare {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "reader returned more bytes than the buffer holds",
            ));
          } else {
            // `read` initialized exactly `count` bytes in the spare region.
            unsafe {
              (*output).set_len(length + count);
            }
            total += count;
          }
        }
        Result::Err(error) => {
          if !(error.kind() == ErrorKind::INTERRUPTED) {
            return Result::Err(error);
          }
        }
      }
    }
    Result::Ok(total)
  }

  /// Fills `buffer` completely or reports an unexpected end of file.
  func read_exact(self: *mut Self, buffer: *mut [u8]) -> Result<(), Error> {
    let raw = buffer as *raw mut [u8];
    let length = raw.len();
    let mut offset = 0usize;
    while offset < length {
      let remaining = tail_mut(buffer, offset);
      match self.read(remaining) {
        Result::Ok(count) => {
          let room = length - offset;
          if count == 0 {
            return Result::Err(Error::new(
              ErrorKind::UNEXPECTED_EOF,
              "failed to fill whole buffer",
            ));
          }
          if count > room {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "reader returned more bytes than the buffer holds",
            ));
          }
          offset += count;
        }
        Result::Err(error) => {
          if !(error.kind() == ErrorKind::INTERRUPTED) {
            return Result::Err(error);
          }
        }
      }
    }
    Result::Ok(())
  }

  /// Appends UTF-8 text to `output` until end of file.
  ///
  /// Invalid UTF-8 returns `InvalidData` and leaves `output` unchanged.
  func read_to_string(
    self: *mut Self,
    output: *mut String,
  ) -> Result<usize, Error> {
    let mut bytes: Vec<u8> = Vec::new();
    let total = match self.read_to_end(&mut bytes) {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); },
    };
    let text = match from_utf8(bytes.as_slice()) {
      Option::Some(value) => value,
      Option::None => {
        return Result::Err(Error::new(
          ErrorKind::INVALID_DATA,
          "stream did not contain valid UTF-8",
        ));
      }
    };
    match (*output).try_push_str(text) {
      Result::Ok(_) => {}
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    }
    Result::Ok(total)
  }
}

/// Returns the mutable suffix of `bytes` starting at `start`.
///
/// The caller keeps the source buffer alive and writes within its bounds.
func tail_mut(bytes: *mut [u8], start: usize) -> *mut [u8] {
  let raw = bytes as *raw mut [u8];
  let length = raw.len();
  unsafe { raw_view(raw.data().add(start).with_len(length - start)) }
}

impl<R: Read + ?Sized> Read for *mut R {
  func read(self: *mut *mut R, buffer: *mut [u8]) -> Result<usize, Error> {
    let target = *self;
    target.read(buffer)
  }
}
