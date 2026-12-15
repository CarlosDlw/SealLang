//! Buffered reading over any `Read` source.

module io;

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use core::str::from_utf8;
use string::String;
use vec::Vec;

/// The default buffer capacity of `BufReader::new` and `BufReader::try_new`.
public const DEFAULT_BUFFER_CAPACITY: usize = 8192;

/// A buffered byte source.
///
/// `fill_buf` exposes the unread buffered bytes and `consume` advances past a
/// prefix. The default methods `read_until`, `skip_until`, and `read_line`
/// avoid truncating delimiters and retry interrupted fills.
public trait BufRead: Read {
  /// Returns the unread buffered bytes, filling the buffer when it is empty.
  func fill_buf(self: *mut Self) -> Result<*[u8], Error>;

  /// Marks `amount` bytes of the current buffer as consumed.
  ///
  /// # Panics
  ///
  /// Panics when `amount` exceeds the bytes available from `fill_buf`.
  func consume(self: *mut Self, amount: usize);

  /// Appends bytes through the first occurrence of `byte`, inclusive.
  func read_until(
    self: *mut Self,
    byte: u8,
    output: *mut Vec<u8>,
  ) -> Result<usize, Error> {
    let mut total = 0usize;
    let mut finished = false;
    while !finished {
      let mut take = 0usize;
      let mut found = false;
      let mut empty = false;
      {
        let available = match self.fill_buf() {
          Result::Ok(value) => value,
          Result::Err(error) => {
            if error.kind() == ErrorKind::INTERRUPTED {
              continue;
            }
            return Result::Err(error);
          }
        };
        let length = available.len();
        if length == 0 {
          empty = true;
        } else {
          let mut index = 0usize;
          while index < length {
            if available[index] == byte {
              index += 1;
              found = true;
              break;
            }
            index += 1;
          }
          take = if found { index } else { length };
          match (*output).try_reserve(take) {
            Result::Ok(_) => {}
            Result::Err(_) => {
              return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
            }
          }
          (*output).extend_from_slice(&available[0..take]);
        }
      }
      if empty {
        finished = true;
      } else {
        total += take;
        self.consume(take);
        if found {
          finished = true;
        }
      }
    }
    Result::Ok(total)
  }

  /// Advances past the first occurrence of `byte`, inclusive.
  func skip_until(self: *mut Self, byte: u8) -> Result<usize, Error> {
    let mut total = 0usize;
    let mut finished = false;
    while !finished {
      let mut take = 0usize;
      let mut found = false;
      let mut empty = false;
      {
        let available = match self.fill_buf() {
          Result::Ok(value) => value,
          Result::Err(error) => {
            if error.kind() == ErrorKind::INTERRUPTED {
              continue;
            }
            return Result::Err(error);
          }
        };
        let length = available.len();
        if length == 0 {
          empty = true;
        } else {
          let mut index = 0usize;
          while index < length {
            if available[index] == byte {
              index += 1;
              found = true;
              break;
            }
            index += 1;
          }
          take = if found { index } else { length };
        }
      }
      if empty {
        finished = true;
      } else {
        total += take;
        self.consume(take);
        if found {
          finished = true;
        }
      }
    }
    Result::Ok(total)
  }

  /// Appends one line, including a trailing `\\n` when present.
  ///
  /// Invalid UTF-8 returns `InvalidData` and leaves `output` unchanged.
  func read_line(self: *mut Self, output: *mut String) -> Result<usize, Error> {
    let mut bytes: Vec<u8> = Vec::new();
    let count = match self.read_until(10u8, &mut bytes) {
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
    Result::Ok(count)
  }
}

/// A reader that buffers reads from an inner `Read` source.
public struct BufReader<R: Read> {
  reader: R,
  buffer: Vec<u8>,
  position: usize,
  filled: usize,
}

impl<R: Read> BufReader<R> {
  /// Wraps `reader` with the default buffer capacity.
  ///
  /// # Panics
  ///
  /// Panics when the default buffer cannot be allocated.
  @track_caller
  public func new(reader: R) -> BufReader<R> {
    match BufReader::try_new(reader) {
      Result::Ok(value) => value,
      Result::Err(_) => panic("BufReader buffer allocation failed"),
    }
  }

  /// Wraps `reader` with the default buffer capacity, or reports allocation
  /// failure as `ErrorKind::OUT_OF_MEMORY`.
  public func try_new(reader: R) -> Result<BufReader<R>, Error> {
    BufReader::with_capacity(DEFAULT_BUFFER_CAPACITY, reader)
  }

  /// Wraps `reader` with a buffer of at least `capacity` bytes.
  ///
  /// A zero capacity is treated as one byte so the buffer can make progress.
  public func with_capacity(
    capacity: usize,
    reader: R,
  ) -> Result<BufReader<R>, Error> {
    let size = if capacity == 0 { 1usize } else { capacity };
    let buffer = match Vec::<u8>::from_elem(0u8, size) {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    Result::Ok(BufReader {
      reader: reader,
      buffer: buffer,
      position: 0,
      filled: 0,
    })
  }

  /// Consumes the wrapper and returns the inner reader.
  ///
  /// Unread buffered bytes are discarded.
  public func into_inner(self: BufReader<R>) -> R {
    self.reader
  }

  /// Returns a shared reference to the inner reader.
  public func get_ref(self: *BufReader<R>) -> *R {
    &(*self).reader
  }

  /// Returns an exclusive reference to the inner reader.
  public func get_mut(self: *mut BufReader<R>) -> *mut R {
    &mut (*self).reader
  }

  /// Returns the unread buffered bytes without filling.
  public func buffer(self: *BufReader<R>) -> *[u8] {
    let base = (*self).buffer.as_ptr();
    let start = (*self).position;
    let length = (*self).filled - start;
    unsafe { owned_view(*self, base.add(start).with_len(length)) }
  }

  /// Returns the buffer capacity in bytes.
  public func capacity(self: *BufReader<R>) -> usize {
    (*self).buffer.len()
  }

  func read_into_buffer(self: *mut BufReader<R>) -> Result<usize, Error> {
    let capacity = (*self).buffer.len();
    (*self).position = 0;
    (*self).filled = 0;
    let data = (*self).buffer.as_mut_ptr();
    let target: *mut [u8] = unsafe { raw_view(data.with_len(capacity)) };
    let reader: *mut R = &mut (*self).reader;
    let result = reader.read(target);
    match result {
      Result::Ok(count) => {
        if count > capacity {
          return Result::Err(Error::new(
            ErrorKind::INVALID_DATA,
            "reader returned more bytes than the buffer holds",
          ));
        }
        (*self).filled = count;
        Result::Ok(count)
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl<R: Read> Read for BufReader<R> {
  func read(self: *mut BufReader<R>, buffer: *mut [u8]) -> Result<usize, Error> {
    let raw = buffer as *raw mut [u8];
    let requested = raw.len();
    if requested == 0 {
      return Result::Ok(0);
    }
    if (*self).position >= (*self).filled {
      let capacity = (*self).buffer.len();
      if requested >= capacity {
        let reader: *mut R = &mut (*self).reader;
        return reader.read(buffer);
      }
      match self.read_into_buffer() {
        Result::Ok(_) => {}
        Result::Err(error) => { return Result::Err(error); }
      }
    }
    let available = match self.fill_buf() {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); },
    };
    let mut count = available.len();
    if count > requested {
      count = requested;
    }
    if count == 0 {
      return Result::Ok(0);
    }
    let data = raw.data();
    let mut index = 0usize;
    while index < count {
      unsafe {
        data.add(index).write(available[index]);
      }
      index += 1;
    }
    self.consume(count);
    Result::Ok(count)
  }
}

impl<R: Read> BufRead for BufReader<R> {
  func fill_buf(self: *mut BufReader<R>) -> Result<*[u8], Error> {
    if (*self).position >= (*self).filled {
      match self.read_into_buffer() {
        Result::Ok(_) => {}
        Result::Err(error) => { return Result::Err(error); }
      }
    }
    let base = (*self).buffer.as_ptr();
    let start = (*self).position;
    let length = (*self).filled - start;
    Result::Ok(unsafe { owned_view(*self, base.add(start).with_len(length)) })
  }

  func consume(self: *mut BufReader<R>, amount: usize) {
    let available = (*self).filled - (*self).position;
    if amount > available {
      panic("BufRead::consume amount exceeds buffered data");
    }
    (*self).position += amount;
    if (*self).position >= (*self).filled {
      (*self).position = 0;
      (*self).filled = 0;
    }
  }
}
