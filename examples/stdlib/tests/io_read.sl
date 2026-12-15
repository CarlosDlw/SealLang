// Coverage for `std::io` errors and the `Read` trait contract.

use std::io::Error;
use std::io::ErrorKind;
use std::io::Read;
use std::io::WriteError;

/// A byte source with configurable partial reads and interrupt injection.
struct MemoryReader {
  data: [u8; 16],
  length: usize,
  position: usize,
  chunk: usize,
  interrupts: usize,
}

impl Read for MemoryReader {
  func read(self: *mut MemoryReader, buffer: *mut [u8]) -> Result<usize, Error> {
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

func memory_reader_bytes(
  bytes: *[u8],
  chunk: usize,
  interrupts: usize,
) -> MemoryReader {
  let mut data: [u8; 16] = [0u8; 16];
  if bytes.len() > data.len() {
    panic("test data exceeds MemoryReader capacity");
  }
  let mut index = 0usize;
  while index < bytes.len() {
    data[index] = bytes[index];
    index += 1;
  }
  MemoryReader {
    data: data,
    length: bytes.len(),
    position: 0,
    chunk: chunk,
    interrupts: interrupts,
  }
}

func memory_reader(text: *str, chunk: usize, interrupts: usize) -> MemoryReader {
  memory_reader_bytes(text.as_bytes(), chunk, interrupts)
}

/// A reader that claims to have written more bytes than the buffer holds.
struct OversizedReader {}

impl Read for OversizedReader {
  func read(self: *mut OversizedReader, buffer: *mut [u8]) -> Result<usize, Error> {
    let _ = self;
    let raw = buffer as *raw [u8];
    Result::Ok(raw.len() + 1usize)
  }
}

test func io_read_error_kinds_and_errors_expose_stable_data() {
  assert!(ErrorKind::NOT_FOUND == ErrorKind::NOT_FOUND);
  assert!(ErrorKind::NOT_FOUND != ErrorKind::PERMISSION_DENIED);
  assert_eq!(ErrorKind::NOT_FOUND.code(), 1u16);
  assert_eq!(ErrorKind::PERMISSION_DENIED.code(), 2u16);
  assert_eq!(ErrorKind::ALREADY_EXISTS.code(), 3u16);
  assert_eq!(ErrorKind::INVALID_INPUT.code(), 4u16);
  assert_eq!(ErrorKind::INVALID_DATA.code(), 5u16);
  assert_eq!(ErrorKind::INTERRUPTED.code(), 6u16);
  assert_eq!(ErrorKind::UNEXPECTED_EOF.code(), 7u16);
  assert_eq!(ErrorKind::WOULD_BLOCK.code(), 8u16);
  assert_eq!(ErrorKind::WRITE_ZERO.code(), 9u16);
  assert_eq!(ErrorKind::DIRECTORY_NOT_EMPTY.code(), 10u16);
  assert_eq!(ErrorKind::IS_DIRECTORY.code(), 11u16);
  assert_eq!(ErrorKind::NOT_DIRECTORY.code(), 12u16);
  assert_eq!(ErrorKind::CROSSES_DEVICES.code(), 13u16);
  assert_eq!(ErrorKind::READ_ONLY.code(), 14u16);
  assert_eq!(ErrorKind::STORAGE_FULL.code(), 15u16);
  assert_eq!(ErrorKind::FILE_TOO_LARGE.code(), 16u16);
  assert_eq!(ErrorKind::UNSUPPORTED.code(), 17u16);
  assert_eq!(ErrorKind::OTHER.code(), 18u16);
  assert_eq!(ErrorKind::OUT_OF_MEMORY.code(), 19u16);
  assert_eq!(ErrorKind::NOT_FOUND.message(), "not found");
  assert_eq!(ErrorKind::OUT_OF_MEMORY.message(), "out of memory");
  let invalid_kind = ErrorKind::INVALID_INPUT;
  let human_kind = format!("{}", invalid_kind);
  assert_eq!(human_kind.as_str(), "invalid input");
  let developer_kind = format!("{:?}", invalid_kind);
  assert_eq!(developer_kind.as_str(), "ErrorKind(4, \"invalid input\")");

  let from_kind = Error::from_kind(ErrorKind::NOT_FOUND);
  assert!(from_kind.kind() == ErrorKind::NOT_FOUND);
  assert!(from_kind.raw_os_error().is_none());
  assert_eq!(from_kind.message(), "not found");

  let from_raw = Error::from_raw(ErrorKind::PERMISSION_DENIED, 13i32);
  assert!(from_raw.kind() == ErrorKind::PERMISSION_DENIED);
  assert_eq!(from_raw.raw_os_error().unwrap(), 13i32);
  match from_raw.write_error() {
    WriteError::Failed(code) => assert_eq!(code, 13i32),
    _ => panic("a raw error maps to Failed with the raw code"),
  }

  let custom = Error::new(ErrorKind::INVALID_INPUT, "custom failure");
  assert!(custom.kind() == ErrorKind::INVALID_INPUT);
  assert!(custom.raw_os_error().is_none());
  assert_eq!(custom.message(), "custom failure");
  let custom_human = format!("{}", custom);
  assert_eq!(custom_human.as_str(), "custom failure");
  let custom_developer = format!("{:?}", custom);
  assert_eq!(custom_developer.as_str(), "Error(\"custom failure\")");
  match from_kind.write_error() {
    WriteError::Failed(code) => assert_eq!(code, 1i32),
    _ => panic("an error without a raw code maps to Failed with the kind code"),
  }
}

test func io_read_to_end_retries_interrupts_and_appends_to_output() {
  let mut reader = memory_reader("hello", 2usize, 2usize);
  let mut bytes: Vec<u8> = Vec::new();
  bytes.extend_from_slice(">>".as_bytes());
  match reader.read_to_end(&mut bytes) {
    Result::Ok(count) => assert_eq!(count, 5usize),
    Result::Err(_) => panic("interrupted reads must be retried"),
  }
  assert_eq!(bytes.as_slice(), ">>hello".as_bytes());
}

test func io_read_to_end_returns_zero_for_an_empty_source() {
  let mut reader = memory_reader("", 0usize, 0usize);
  let mut bytes: Vec<u8> = Vec::new();
  match reader.read_to_end(&mut bytes) {
    Result::Ok(count) => assert_eq!(count, 0usize),
    Result::Err(_) => panic("an empty source is not an error"),
  }
  assert!(bytes.is_empty());
}

test func io_read_exact_reports_unexpected_eof_with_partial_bytes() {
  let mut reader = memory_reader("abc", 0usize, 0usize);
  let mut buffer: [u8; 5] = [0u8; 5];
  match reader.read_exact(&mut buffer[..]) {
    Result::Ok(_) => panic("five bytes cannot be read from three"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::UNEXPECTED_EOF),
  }
  assert_eq!(&buffer[0..3], "abc".as_bytes());
}

test func io_read_exact_retries_interrupts_before_short_reads() {
  let mut reader = memory_reader("abcd", 1usize, 1usize);
  let mut buffer: [u8; 4] = [0u8; 4];
  match reader.read_exact(&mut buffer[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("read_exact retries interrupted reads"),
  }
  assert_eq!(&buffer[..], "abcd".as_bytes());
}

test func io_read_to_end_rejects_an_oversized_read_result() {
  let mut reader = OversizedReader {};
  let mut bytes: Vec<u8> = Vec::new();
  match reader.read_to_end(&mut bytes) {
    Result::Ok(_) => panic("a read longer than the buffer is invalid"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_DATA),
  }
  assert!(bytes.is_empty());
}

test func io_read_to_string_rejects_invalid_utf8_without_appending() {
  let raw: [u8; 3] = [0x61u8, 0xffu8, 0x62u8];
  let mut reader = memory_reader_bytes(&raw[..], 0usize, 0usize);
  let mut text = String::new();
  text.push_str("keep");
  match reader.read_to_string(&mut text) {
    Result::Ok(_) => panic("invalid UTF-8 must fail"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_DATA),
  }
  assert_eq!(text.as_str(), "keep");
}

test func io_read_to_string_appends_valid_utf8() {
  let mut reader = memory_reader("world", 2usize, 0usize);
  let mut text = String::new();
  text.push_str("hello ");
  match reader.read_to_string(&mut text) {
    Result::Ok(count) => assert_eq!(count, 5usize),
    Result::Err(_) => panic("valid UTF-8 must be accepted"),
  }
  assert_eq!(text.as_str(), "hello world");
}

test func io_read_delegates_through_a_mutable_reader_pointer() {
  let mut reader = memory_reader("data", 0usize, 0usize);
  let mut pointer: *mut MemoryReader = &mut reader;
  let mut bytes: Vec<u8> = Vec::new();
  match pointer.read_to_end(&mut bytes) {
    Result::Ok(count) => assert_eq!(count, 4usize),
    Result::Err(_) => panic("a mutable reader pointer delegates Read"),
  }
  assert_eq!(bytes.as_slice(), "data".as_bytes());
}
