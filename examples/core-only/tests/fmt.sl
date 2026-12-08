// The formatting protocol is reachable from a `core`-only package: it writes
// through a fixed buffer and never asks for an allocator.

use core::fmt::Argument;
use core::fmt::Error;
use core::fmt::Format;
use core::fmt::Hole;
use core::fmt::Human;
use core::fmt::Message;
use core::fmt::Spec;
use core::fmt::write_message;
use core::io::FixedBuffer;

func format_one<T: Format<Human>>(
  buffer: *mut FixedBuffer,
  value: *T,
) -> Result<(), Error> {
  let argument = Argument::human(value);
  let arguments = [argument];
  let holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let message = Message {
    literal: "{}",
    holes: &holes[..],
    arguments: &arguments[..],
  };
  write_message(buffer, &message)
}

test func a_core_program_formats_into_a_fixed_buffer() {
  let mut storage: [u8; 64] = [0u8; 64];
  let mut buffer = FixedBuffer::new(&mut storage[..]);
  let integer = -7;
  let float = 1.5f64;
  format_one(&mut buffer, &integer).unwrap();
  assert_eq(buffer.as_str().unwrap(), "-7");

  let mut storage2: [u8; 64] = [0u8; 64];
  let mut buffer2 = FixedBuffer::new(&mut storage2[..]);
  format_one(&mut buffer2, &float).unwrap();
  assert_eq(buffer2.as_str().unwrap(), "1.5");
}
