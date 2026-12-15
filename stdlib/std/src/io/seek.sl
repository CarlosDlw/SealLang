//! Random access on byte streams.

module io;

use core::io::Error;
use core::io::ErrorKind;
use core::result::Result;

/// The reference point of a seek operation.
public enum SeekFrom {
  /// An absolute byte offset from the start of the stream.
  Start(u64),
  /// A signed offset from the end of the stream.
  End(i64),
  /// A signed offset from the current position.
  Current(i64),
}

impl Copy for SeekFrom {}

/// A stream that supports changing its cursor position.
public trait Seek {
  /// Moves the cursor and returns the new absolute position.
  func seek(self: *mut Self, position: SeekFrom) -> Result<u64, Error>;

  /// Moves to the start of the stream.
  func rewind(self: *mut Self) -> Result<u64, Error> {
    self.seek(SeekFrom::Start(0u64))
  }

  /// Returns the current absolute position.
  func stream_position(self: *mut Self) -> Result<u64, Error> {
    self.seek(SeekFrom::Current(0i64))
  }

  /// Moves by a signed offset from the current position.
  func seek_relative(self: *mut Self, offset: i64) -> Result<u64, Error> {
    self.seek(SeekFrom::Current(offset))
  }
}

impl<S: Seek + ?Sized> Seek for *mut S {
  func seek(self: *mut *mut S, position: SeekFrom) -> Result<u64, Error> {
    let target = *self;
    target.seek(position)
  }
}

impl<R: Read + Seek> Seek for BufReader<R> {
  func seek(self: *mut BufReader<R>, position: SeekFrom) -> Result<u64, Error> {
    let unread = (*self).filled - (*self).position;
    match position {
      SeekFrom::Start(value) => {
        (*self).position = 0;
        (*self).filled = 0;
        let reader: *mut R = &mut (*self).reader;
        reader.seek(SeekFrom::Start(value))
      }
      SeekFrom::End(offset) => {
        (*self).position = 0;
        (*self).filled = 0;
        let reader: *mut R = &mut (*self).reader;
        reader.seek(SeekFrom::End(offset))
      }
      SeekFrom::Current(offset) => {
        if offset == 0 {
          let reader: *mut R = &mut (*self).reader;
          let underlying = match reader.seek(SeekFrom::Current(0i64)) {
            Result::Ok(value) => value,
            Result::Err(error) => { return Result::Err(error); },
          };
          if underlying < (unread as u64) {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "buffered reader position is inconsistent",
            ));
          }
          Result::Ok(underlying - (unread as u64))
        } else {
          let delta = match adjust_current(offset, unread) {
            Result::Ok(value) => value,
            Result::Err(error) => { return Result::Err(error); },
          };
          (*self).position = 0;
          (*self).filled = 0;
          let reader: *mut R = &mut (*self).reader;
          reader.seek(SeekFrom::Current(delta))
        }
      }
    }
  }
}

const I64_MIN: i128 = -9_223_372_036_854_775_808;
const I64_MAX: i128 = 9_223_372_036_854_775_807;
const U64_TO_I64_MAX: u64 = 9_223_372_036_854_775_807;

/// Converts a non-negative absolute position to the platform signed offset.
internal func checked_start(position: u64) -> Result<i64, Error> {
  if position > U64_TO_I64_MAX {
    Result::Err(Error::new(
      ErrorKind::INVALID_INPUT,
      "seek position exceeds the platform offset range",
    ))
  } else {
    Result::Ok(position as i64)
  }
}

/// Returns `offset - amount` when it fits a signed 64-bit offset.
internal func adjust_current(offset: i64, amount: usize) -> Result<i64, Error> {
  let value = (offset as i128) - (amount as i128);
  if value < I64_MIN || value > I64_MAX {
    Result::Err(Error::new(
      ErrorKind::INVALID_INPUT,
      "seek adjustment exceeds the platform offset range",
    ))
  } else {
    Result::Ok(value as i64)
  }
}
