// Coverage for the hosted formatting helpers: the owned-string sink, direct
// message writing, ToString, and the String/Vec presentations.

use std::fmt::Argument;
use std::fmt::Error;
use std::fmt::Hole;
use std::fmt::Message;
use std::fmt::Spec;
use std::fmt::format_message;
use std::fmt::write_message;
use std::io::FixedBuffer;
use std::string::String;
use std::vec::Vec;

test func format_message_reserves_the_literal_and_returns_its_content() {
  let value = 42;
  let args = [Argument::human(&value)];
  let holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let message = Message {
    literal: "{}",
    holes: &holes[..],
    arguments: &args[..],
  };
  let text = format_message(&message);
  assert_eq(text.as_str(), "42");
  assert_eq(text.len(), 2);
  assert_eq(text.capacity(), 2);
}

test func format_message_applies_hole_specs() {
  let value = 7;
  let args = [Argument::human(&value)];
  let holes = [Hole {
    start: 1,
    end: 6,
    argument: 0,
    spec: right_aligned(4),
  }];
  let message = Message {
    literal: "[{:>4}]",
    holes: &holes[..],
    arguments: &args[..],
  };
  let text = format_message(&message);
  assert_eq(text.as_str(), "[   7]");
}

test func write_message_accepts_a_caller_sink() {
  let value = 42;
  let args = [Argument::human(&value)];
  let holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let message = Message {
    literal: "{}",
    holes: &holes[..],
    arguments: &args[..],
  };
  let mut storage: [u8; 8] = [0u8; 8];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match write_message(&mut sink, &message) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("write_message must accept a FixedBuffer"),
  }
  assert_eq(sink.as_str().unwrap(), "42");
}

test func write_message_reports_an_unsupported_spec() {
  let value = 42;
  let args = [Argument::human(&value)];
  let holes = [Hole {
    start: 0,
    end: 4,
    argument: 0,
    spec: precision_spec(2),
  }];
  let message = Message {
    literal: "{:.2}",
    holes: &holes[..],
    arguments: &args[..],
  };
  let mut storage: [u8; 8] = [0u8; 8];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match write_message(&mut sink, &message) {
    Result::Ok(_) => panic("an integer does not accept precision"),
    Result::Err(error) => match error {
      Error::UnsupportedSpec => {}
      _ => panic("the failure must name the unsupported specification"),
    },
  }
  assert_eq(sink.len(), 0);
}

test func write_message_reports_a_sink_failure() {
  let text = "hello";
  let args = [Argument::human(&text)];
  let holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let message = Message {
    literal: "{}",
    holes: &holes[..],
    arguments: &args[..],
  };
  let mut storage: [u8; 1] = [0u8; 1];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  match write_message(&mut sink, &message) {
    Result::Ok(_) => panic("the message does not fit in one byte"),
    Result::Err(error) => match error {
      Error::WriteFailed => {}
      _ => panic("a full sink must report a write failure"),
    },
  }
}

test func to_string_formats_borrowed_values() {
  let number = 7;
  assert_eq(number.to_string().as_str(), "7");
  let text = "hello";
  assert_eq(text.to_string().as_str(), "hello");
}

test func string_and_vec_keep_their_native_presentations() {
  let text = match String::from_str("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the test string allocates"),
  };
  assert_eq(text.to_string().as_str(), "hello");

  let values = [1, 2, 3];
  let slice = &values[..];
  let vector: Vec<i32> = match Vec::from_slice(slice) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the test vector allocates"),
  };
  assert_eq(vector.to_string().as_str(), "[1, 2, 3]");
}

func right_aligned(width: usize) -> Spec {
  let mut spec = Spec::default();
  spec.width = width;
  spec.align = core::fmt::Align::Right;
  spec
}

func precision_spec(value: usize) -> Spec {
  let mut spec = Spec::default();
  spec.precision = Option::Some(value);
  spec
}
