// Coverage for the byte-writer contract and the hosted std::io handles.

use std::io::FixedBuffer;
use std::io::STDOUT_BUFFER;
use std::io::Stderr;
use std::io::Stdout;
use std::io::Write;
use std::io::WriteError;

/// A writer that accepts at most `chunk` bytes per call.
struct PartialSink {
  storage: [u8; 16],
  length: usize,
  chunk: usize,
}

impl PartialSink {
  func new(chunk: usize) -> PartialSink {
    PartialSink {
      storage: [0u8; 16],
      length: 0,
      chunk: chunk,
    }
  }

  func as_bytes(self: *PartialSink) -> *[u8] {
    &(*self).storage[0..(*self).length]
  }
}

impl Write for PartialSink {
  func write(self: *mut PartialSink, bytes: *[u8]) -> Result<usize, WriteError> {
    let mut limit = (*self).chunk;
    if bytes.len() < limit {
      limit = bytes.len();
    }
    let room = (*self).storage.len() - (*self).length;
    if room < limit {
      limit = room;
    }
    if limit == 0 && bytes.len() != 0 {
      return Result::Err(WriteError::Overflow);
    }
    let mut index: usize = 0;
    while index < limit {
      (*self).storage[(*self).length + index] = bytes[index];
      index += 1;
    }
    (*self).length += limit;
    Result::Ok(limit)
  }
}

/// A writer that makes no progress on a non-empty request.
struct StalledSink {}

impl Write for StalledSink {
  func write(self: *mut StalledSink, bytes: *[u8]) -> Result<usize, WriteError> {
    Result::Ok(0)
  }
}

test func fixed_buffer_rejects_an_overflow_without_changing_content() {
  let mut storage: [u8; 4] = [0u8; 4];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match sink.write_all("abcd".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("four bytes fit in four bytes"),
  }
  match sink.write_all("e".as_bytes()) {
    Result::Ok(_) => panic("a fifth byte must overflow"),
    Result::Err(error) => match error {
      WriteError::Overflow => {}
      _ => panic("the failure must be an overflow"),
    },
  }
  assert_eq(sink.as_str().unwrap(), "abcd");
}

test func fixed_buffer_preserves_utf8_boundaries() {
  let mut storage: [u8; 8] = [0u8; 8];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match sink.write_all("hé".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("valid UTF-8 fits"),
  }
  assert_eq(sink.as_str().unwrap(), "hé");
}

test func fixed_buffer_reports_malformed_bytes() {
  let mut storage: [u8; 4] = [0u8; 4];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match sink.write_all(&[0xffu8][..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the raw writer accepts bytes"),
  }
  assert_eq(sink.len(), 1);
  match sink.as_str() {
    Option::Some(_) => panic("malformed bytes have no string view"),
    Option::None => {}
  }
}

test func write_all_retries_partial_writes() {
  let mut sink = PartialSink::new(2);
  match sink.write_all("abcde".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("a two-byte sink accepts five bytes over three calls"),
  }
  assert_eq(sink.length, 5);
  assert_eq(sink.as_bytes(), "abcde".as_bytes());
}

test func write_all_rejects_a_writer_that_makes_no_progress() {
  let mut sink = StalledSink {};
  match sink.write_all("x".as_bytes()) {
    Result::Ok(_) => panic("zero accepted bytes on a non-empty request must fail"),
    Result::Err(error) => match error {
      WriteError::Failed(0) => {}
      _ => panic("the failure must report zero progress"),
    },
  }
}

test func a_mutable_pointer_forwards_the_writer_protocol() {
  let mut storage: [u8; 8] = [0u8; 8];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  let mut pointer = &mut sink;
  let erased: *mut dyn Write = &mut pointer;
  match erased.write_all("ok".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the pointer forwards to the fixed buffer"),
  }
  assert_eq(sink.as_str().unwrap(), "ok");
}

test func standard_writers_construct_and_flush_empty_buffers() {
  assert_eq(STDOUT_BUFFER, 256);
  let mut out = Stdout::new();
  match out.flush() {
    Result::Ok(_) => {}
    Result::Err(_) => panic("an empty stdout flush succeeds"),
  }
  let mut err = Stderr::new();
  match err.flush() {
    Result::Ok(_) => {}
    Result::Err(_) => panic("an empty stderr flush succeeds"),
  }
}
