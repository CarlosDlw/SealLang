// Coverage for `std::io::Seek` and buffered seek adjustment.

use std::io::BufReader;
use std::io::Error;
use std::io::ErrorKind;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

/// A seekable in-memory byte stream.
struct MemoryStream {
  data: [u8; 16],
  length: usize,
  position: usize,
  reads: usize,
}

impl MemoryStream {
  func new(text: *str) -> MemoryStream {
    let mut data: [u8; 16] = [0u8; 16];
    let bytes = text.as_bytes();
    if bytes.len() > data.len() {
      panic("test data exceeds MemoryStream capacity");
    }
    let mut index = 0usize;
    while index < bytes.len() {
      data[index] = bytes[index];
      index += 1;
    }
    MemoryStream {
      data: data,
      length: bytes.len(),
      position: 0,
      reads: 0,
    }
  }
}

impl Read for MemoryStream {
  func read(self: *mut MemoryStream, buffer: *mut [u8]) -> Result<usize, Error> {
    (*self).reads += 1;
    let raw = buffer as *raw mut [u8];
    let room = raw.len();
    let left = (*self).length - (*self).position;
    let count = if left < room { left } else { room };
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

impl Seek for MemoryStream {
  func seek(self: *mut MemoryStream, position: SeekFrom) -> Result<u64, Error> {
    let mut origin: i128 = 0;
    match position {
      SeekFrom::Start(value) => {
        if value > 9_223_372_036_854_775_807u64 {
          return Result::Err(Error::new(
            ErrorKind::INVALID_INPUT,
            "seek position exceeds the platform offset range",
          ));
        }
        origin = value as i128;
      }
      SeekFrom::Current(offset) => {
        origin = ((*self).position as i128) + (offset as i128);
      }
      SeekFrom::End(offset) => {
        origin = ((*self).length as i128) + (offset as i128);
      }
    }
    if origin < 0 {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "seek position is before the start of the stream",
      ));
    }
    if origin > 9_223_372_036_854_775_807i128 {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "seek position exceeds the platform offset range",
      ));
    }
    (*self).position = origin as usize;
    Result::Ok((*self).position as u64)
  }
}

test func io_seek_memory_stream_supports_every_origin_and_rewind() {
  let mut stream = MemoryStream::new("abcdef");
  match stream.seek(SeekFrom::Start(2u64)) {
    Result::Ok(position) => assert_eq!(position, 2u64),
    Result::Err(_) => panic("start seek fits"),
  }
  match stream.seek(SeekFrom::Current(3i64)) {
    Result::Ok(position) => assert_eq!(position, 5u64),
    Result::Err(_) => panic("current seek fits"),
  }
  match stream.seek(SeekFrom::End(-4i64)) {
    Result::Ok(position) => assert_eq!(position, 2u64),
    Result::Err(_) => panic("end seek fits"),
  }
  match stream.stream_position() {
    Result::Ok(position) => assert_eq!(position, 2u64),
    Result::Err(_) => panic("stream_position reports the cursor"),
  }
  match stream.seek_relative(1i64) {
    Result::Ok(position) => assert_eq!(position, 3u64),
    Result::Err(_) => panic("relative seek fits"),
  }
  match stream.rewind() {
    Result::Ok(position) => assert_eq!(position, 0u64),
    Result::Err(_) => panic("rewind returns to zero"),
  }
  match stream.seek(SeekFrom::Start(9_223_372_036_854_775_808u64)) {
    Result::Ok(_) => panic("a position above i64::MAX is rejected"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_INPUT),
  }
}

test func io_seek_bufreader_accounts_for_unread_buffered_bytes() {
  let stream = MemoryStream::new("abcdef");
  let mut reader = match BufReader::with_capacity(4usize, stream) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("small buffer allocation succeeds"),
  };
  let mut storage: [u8; 2] = [0u8; 2];
  match reader.read(&mut storage[..]) {
    Result::Ok(count) => assert_eq!(count, 2usize),
    Result::Err(_) => panic("buffered read succeeds"),
  }
  assert_eq!(&storage[..], "ab".as_bytes());
  // The underlying reader is at offset 4; two buffered bytes remain.
  match reader.stream_position() {
    Result::Ok(position) => assert_eq!(position, 2u64),
    Result::Err(_) => panic("stream_position compensates for buffered bytes"),
  }
  match reader.seek(SeekFrom::Current(1i64)) {
    Result::Ok(position) => assert_eq!(position, 3u64),
    Result::Err(_) => panic("relative seek adjusts for buffered bytes"),
  }
  let mut one: [u8; 1] = [0u8; 1];
  match reader.read_exact(&mut one[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("read after seek succeeds"),
  }
  assert_eq!(one[0], 100u8);
}

test func io_seek_bufreader_start_and_end_discard_buffered_data() {
  let stream = MemoryStream::new("abcdef");
  let mut reader = match BufReader::with_capacity(4usize, stream) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("small buffer allocation succeeds"),
  };
  let mut all: [u8; 6] = [0u8; 6];
  match reader.read_exact(&mut all[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the full stream reads"),
  }
  match reader.seek(SeekFrom::Start(5u64)) {
    Result::Ok(position) => assert_eq!(position, 5u64),
    Result::Err(_) => panic("start seek succeeds"),
  }
  let mut one: [u8; 1] = [0u8; 1];
  match reader.read_exact(&mut one[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("read after start seek succeeds"),
  }
  assert_eq!(one[0], 102u8);
  match reader.seek(SeekFrom::End(-2i64)) {
    Result::Ok(position) => assert_eq!(position, 4u64),
    Result::Err(_) => panic("end seek succeeds"),
  }
  match reader.read_exact(&mut one[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("read after end seek succeeds"),
  }
  assert_eq!(one[0], 101u8);
}

test func io_seek_bufreader_zero_relative_seek_keeps_underlying_position() {
  let stream = MemoryStream::new("abcdef");
  let mut reader = match BufReader::with_capacity(4usize, stream) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("small buffer allocation succeeds"),
  };
  let mut first: [u8; 1] = [0u8; 1];
  match reader.read_exact(&mut first[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("first byte reads"),
  }
  match reader.seek(SeekFrom::Current(0i64)) {
    Result::Ok(position) => assert_eq!(position, 1u64),
    Result::Err(_) => panic("zero relative seek reports the logical position"),
  }
  let mut second: [u8; 1] = [0u8; 1];
  match reader.read_exact(&mut second[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the buffered byte remains readable"),
  }
  assert_eq!(second[0], 98u8);
}

test func io_seek_memory_stream_rejects_a_position_before_zero() {
  let mut stream = MemoryStream::new("abc");
  match stream.seek(SeekFrom::Current(-1i64)) {
    Result::Ok(_) => panic("negative positions are rejected"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_INPUT),
  }
}

