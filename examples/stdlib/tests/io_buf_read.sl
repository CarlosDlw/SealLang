// Coverage for `std::io::BufRead` and `BufReader`.

use std::io::BufReader;
use std::io::Error;
use std::io::ErrorKind;
use std::io::Read;
use std::vec::Vec;

/// A byte source with configurable partial reads and interrupt injection.
struct Source {
  data: [u8; 16],
  length: usize,
  position: usize,
  chunk: usize,
  interrupts: usize,
  reads: usize,
}

func source_bytes(bytes: *[u8], chunk: usize, interrupts: usize) -> Source {
  let mut data: [u8; 16] = [0u8; 16];
  if bytes.len() > data.len() {
    panic("test data exceeds Source capacity");
  }
  let mut index = 0usize;
  while index < bytes.len() {
    data[index] = bytes[index];
    index += 1;
  }
  Source {
    data: data,
    length: bytes.len(),
    position: 0,
    chunk: chunk,
    interrupts: interrupts,
    reads: 0,
  }
}

func source(text: *str, chunk: usize, interrupts: usize) -> Source {
  source_bytes(text.as_bytes(), chunk, interrupts)
}

/// A source that claims to have produced more bytes than the buffer holds.
struct Oversized {}

impl Read for Oversized {
  func read(self: *mut Oversized, buffer: *mut [u8]) -> Result<usize, Error> {
    let _ = self;
    let raw = buffer as *raw [u8];
    Result::Ok(raw.len() + 1usize)
  }
}

impl Read for Source {
  func read(self: *mut Source, buffer: *mut [u8]) -> Result<usize, Error> {
    (*self).reads += 1;
    if (*self).interrupts > 0 {
      (*self).interrupts -= 1;
      return Result::Err(Error::from_kind(ErrorKind::INTERRUPTED));
    }
    let raw = buffer as *raw mut [u8];
    let room = raw.len();
    let left = (*self).length - (*self).position;
    let mut count = if left < room { left } else { room };
    if (*self).chunk > 0 && count > (*self).chunk {
      count = (*self).chunk;
    }
    let target = raw.data();
    let mut index = 0usize;
    while index < count {
      // The buffer view covers `room` writable bytes and `count <= room`.
      unsafe {
        target.add(index).write((*self).data[(*self).position + index]);
      }
      index += 1;
    }
    (*self).position += count;
    Result::Ok(count)
  }
}

test func io_buf_read_until_includes_delimiter_and_stops_at_eof() {
  let mut reader = match BufReader::with_capacity(4usize, source("one\ntwo", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  let mut line: Vec<u8> = Vec::new();
  match reader.read_until(10u8, &mut line) {
    Result::Ok(count) => assert_eq!(count, 4usize),
    Result::Err(_) => panic("first delimiter read succeeds"),
  }
  assert_eq!(line.as_slice(), "one\n".as_bytes());
  line.clear();
  match reader.read_until(10u8, &mut line) {
    Result::Ok(count) => assert_eq!(count, 3usize),
    Result::Err(_) => panic("second delimiter read succeeds"),
  }
  assert_eq!(line.as_slice(), "two".as_bytes());
  line.clear();
  match reader.read_until(10u8, &mut line) {
    Result::Ok(count) => assert_eq!(count, 0usize),
    Result::Err(_) => panic("a finished stream returns zero"),
  }
  assert!(line.is_empty());
}

test func io_buf_read_until_retries_interrupted_fills() {
  let mut reader = match BufReader::with_capacity(4usize, source("abc", 0usize, 1usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  let mut bytes: Vec<u8> = Vec::new();
  match reader.read_until(10u8, &mut bytes) {
    Result::Ok(count) => assert_eq!(count, 3usize),
    Result::Err(_) => panic("read_until retries interrupted fills"),
  }
  assert_eq!(bytes.as_slice(), "abc".as_bytes());
}

test func io_buf_read_line_validates_utf8_and_preserves_output() {
  let raw: [u8; 6] = [0x6fu8, 0x6bu8, 0x0au8, 0xffu8, 0x0au8, 0x21u8];
  let mut reader = match BufReader::with_capacity(3usize, source_bytes(&raw[..], 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  let mut text = String::new();
  match reader.read_line(&mut text) {
    Result::Ok(count) => assert_eq!(count, 3usize),
    Result::Err(_) => panic("valid line succeeds"),
  }
  assert_eq!(text.as_str(), "ok\n");
  match reader.read_line(&mut text) {
    Result::Ok(_) => panic("invalid UTF-8 line must fail"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_DATA),
  }
  assert_eq!(text.as_str(), "ok\n");
}

test func io_buf_read_skip_until_counts_delimiter_and_eof_bytes() {
  let mut reader = match BufReader::with_capacity(2usize, source("ab:cd", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  match reader.skip_until(58u8) {
    Result::Ok(count) => assert_eq!(count, 3usize),
    Result::Err(_) => panic("skip_until finds the delimiter"),
  }
  let mut tail: Vec<u8> = Vec::new();
  match reader.read_until(122u8, &mut tail) {
    Result::Ok(count) => assert_eq!(count, 2usize),
    Result::Err(_) => panic("remaining bytes read"),
  }
  assert_eq!(tail.as_slice(), "cd".as_bytes());
  match reader.skip_until(58u8) {
    Result::Ok(count) => assert_eq!(count, 0usize),
    Result::Err(_) => panic("skipping at EOF returns zero"),
  }
}

test func io_buf_reader_fill_buf_consume_and_buffer_views() {
  let mut reader = match BufReader::with_capacity(4usize, source("abcdef", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  match reader.fill_buf() {
    Result::Ok(view) => assert_eq!(view, "abcd".as_bytes()),
    Result::Err(_) => panic("first fill succeeds"),
  }
  reader.consume(2usize);
  assert_eq!(reader.buffer(), "cd".as_bytes());
  match reader.fill_buf() {
    Result::Ok(view) => assert_eq!(view, "cd".as_bytes()),
    Result::Err(_) => panic("remaining buffer is visible"),
  }
  reader.consume(2usize);
  match reader.fill_buf() {
    Result::Ok(view) => assert_eq!(view, "ef".as_bytes()),
    Result::Err(_) => panic("next fill succeeds"),
  }
  reader.consume(2usize);
  match reader.fill_buf() {
    Result::Ok(view) => assert!(view.is_empty()),
    Result::Err(_) => panic("EOF is an empty view, not an error"),
  }
}

test func io_buf_reader_zero_capacity_uses_one_byte() {
  let mut reader = match BufReader::with_capacity(0usize, source("ab", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("zero capacity is treated as one byte"),
  };
  assert_eq!(reader.capacity(), 1usize);
  let mut bytes: Vec<u8> = Vec::new();
  match reader.read_to_end(&mut bytes) {
    Result::Ok(count) => assert_eq!(count, 2usize),
    Result::Err(_) => panic("one-byte buffer drains the source"),
  }
  assert_eq!(bytes.as_slice(), "ab".as_bytes());
}

test func io_buf_reader_read_large_buffer_bypasses_buffering() {
  let mut reader = match BufReader::with_capacity(2usize, source("abcdef", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  let mut large: [u8; 6] = [0u8; 6];
  match reader.read(&mut large[..]) {
    Result::Ok(count) => assert_eq!(count, 6usize),
    Result::Err(_) => panic("large read succeeds"),
  }
  assert_eq!(&large[..], "abcdef".as_bytes());
  let inner = reader.get_ref();
  assert_eq!((*inner).reads, 1usize);
}

test func io_buf_reader_into_inner_discards_unread_bytes_and_exposes_refs() {
  let mut reader = match BufReader::with_capacity(4usize, source("abcdef", 0usize, 0usize)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  let mut one: [u8; 1] = [0u8; 1];
  match reader.read_exact(&mut one[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("buffered first byte reads"),
  }
  let inner = reader.get_ref();
  assert_eq!((*inner).position, 4usize);
  let mutable = reader.get_mut();
  (*mutable).position = 5usize;
  let inner = reader.into_inner();
  assert_eq!(inner.position, 5usize);
}

test func io_buf_reader_reports_an_oversized_inner_read() {
  let mut reader = match BufReader::with_capacity(4usize, Oversized {}) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("buffer allocation succeeds"),
  };
  match reader.fill_buf() {
    Result::Ok(_) => panic("an oversized read is invalid"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_DATA),
  }
}
