// Coverage for the format, write, and writeln macros: their exact output, the
// grammar they accept, the order they evaluate in, and the errors they report.
// The process-level bytes of print/println/eprint/eprintln, the literal and
// argument limits, and the compile-time diagnostics live in the CLI tests,
// which can see stdout, stderr, and a rejected build.

use std::fmt::Developer;
use std::fmt::Error;
use std::fmt::Format;
use std::fmt::Formatter;
use std::fmt::Human;
use std::fmt::write;
use std::fmt::writeln;
use std::io::FixedBuffer;
use std::vec::Vec;

struct Money {
  cents: i32,
}

impl Format<Human> for Money {
  func fmt(self: *Money, f: *mut Formatter) -> Result<(), Error> {
    f.integer((*self).cents as i128, 32)
  }
}

impl Format<Developer> for Money {
  func fmt(self: *Money, f: *mut Formatter) -> Result<(), Error> {
    let mut structure = f.structure("Money");
    structure.field("cents", &(*self).cents)?;
    structure.finish()
  }
}

enum Marker {
  Empty,
}

type MarkerAlias = Marker;

impl Format<Human> for Marker {
  func fmt(self: *Marker, f: *mut Formatter) -> Result<(), Error> {
    let _ = self;
    f.write_literal("marker")
  }
}

impl Format<Developer> for Marker {
  func fmt(self: *Marker, f: *mut Formatter) -> Result<(), Error> {
    let _ = self;
    f.write_literal("Marker::Empty")
  }
}

const MARKER_LABEL: *str = "label";

func tick(counter: *mut i32) -> i32 {
  *counter = *counter + 1;
  *counter
}

func pick(counter: *mut i32, sink: *mut FixedBuffer) -> *mut FixedBuffer {
  *counter = *counter + 1;
  sink
}

test func unit_variants_are_temporaries_not_places() {
  assert_eq(format!("{}", Marker::Empty).as_str(), "marker");
  assert_eq(format!("{:?}", Marker::Empty).as_str(), "Marker::Empty");
  assert_eq(format!("({})", (Marker::Empty)).as_str(), "(marker)");
  assert_eq(format!("{}", MarkerAlias::Empty).as_str(), "marker");
  assert_eq(format!("{}", MARKER_LABEL).as_str(), "label");
}

test func places_are_borrowed_not_moved() {
  let text = match String::from_str("owned") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the test string is valid"),
  };
  assert_eq(format!("{}", text).as_str(), "owned");
  assert_eq(text.as_str(), "owned");
}

test func format_returns_the_exact_message() {
  assert_eq(format!().as_str(), "");
  assert_eq(format!("plain text").as_str(), "plain text");
  assert_eq(format!("{}", 42).as_str(), "42");
  assert_eq(format!("{} {}", 1, 2).as_str(), "1 2");
  assert_eq(format!("{0}{1}{0}", 7, 8).as_str(), "787");
  assert_eq(format!("{1} {0} {1}", 7, 8).as_str(), "8 7 8");
  assert_eq(format!("{name}={value}", name = "x", value = 3).as_str(), "x=3");
  assert_eq(
    format!("{left}{left}{right}", left = "a", right = "b").as_str(),
    "aab",
  );
  assert_eq(format!("{}", "text").as_str(), "text");
  assert_eq(format!("{}", 'q').as_str(), "q");
  assert_eq(format!("{}", true).as_str(), "true");
  assert_eq(format!("{}", ()).as_str(), "()");
  assert_eq(format!("{} {} {}", 1 + 2 * 3, (4), "x").as_str(), "7 4 x");
  assert_eq(
    format!("[{:?}] [{:?}]", Option::Some(1), Option::<i32>::None).as_str(),
    "[Some(1)] [None]",
  );
}

test func format_collapses_escaped_braces_in_the_literal_only() {
  assert_eq(format!("{{}}").as_str(), "{}");
  assert_eq(format!("{{{}}}", 7).as_str(), "{7}");
  assert_eq(format!("{{{{}}}}").as_str(), "{{}}");
  assert_eq(format!("a}}b").as_str(), "a}b");
  let value: *str = "{{value}}";
  assert_eq(format!("{}", value).as_str(), "{{value}}");
  assert_eq(format!("{:?}", value).as_str(), "\"{{value}}\"");
}

test func format_cooks_offsets_after_escapes_and_multibyte_text() {
  assert_eq(format!("a\tb{}", 1).as_str(), "a\tb1");
  assert_eq(format!("a\\b{}", 1).as_str(), "a\\b1");
  assert_eq(format!("a\"b{}", 1).as_str(), "a\"b1");
  assert_eq(format!("a\0b{}", 1).as_str(), "a\0b1");
  assert_eq(format!("🦀{}🦀", 1).as_str(), "🦀1🦀");
  assert_eq(format!("é{}é{}", 1, 2).as_str(), "é1é2");
  assert_eq(format!("{}\t{}", 1, 2).as_str(), "1\t2");
}

test func format_applies_integer_presentations() {
  assert_eq(format!("{}", -12).as_str(), "-12");
  assert_eq(format!("{:+}", 5).as_str(), "+5");
  assert_eq(format!("{:+}", -5).as_str(), "-5");
  assert_eq(format!("{: }", 5).as_str(), " 5");
  assert_eq(format!("{:b}", 5).as_str(), "101");
  assert_eq(format!("{:o}", 8).as_str(), "10");
  assert_eq(format!("{:x}", 255).as_str(), "ff");
  assert_eq(format!("{:X}", 255).as_str(), "FF");
  assert_eq(format!("{:#x}", 255).as_str(), "0xff");
  assert_eq(format!("{:#X}", 255).as_str(), "0XFF");
  assert_eq(format!("{:#b}", 5).as_str(), "0b101");
  assert_eq(format!("{:#o}", 8).as_str(), "0o10");
  assert_eq(format!("{:08}", 42).as_str(), "00000042");
  assert_eq(format!("{:#010x}", 255).as_str(), "0x000000ff");
  assert_eq(format!("{:5}", 42).as_str(), "   42");
  assert_eq(format!("{:<5}|", 42).as_str(), "42   |");
  assert_eq(format!("{:^5}|", 42).as_str(), " 42  |");
  assert_eq(format!("{:*^7}|", 42).as_str(), "**42***|");
  assert_eq(format!("{:+06}", 42).as_str(), "+00042");
}

test func format_applies_float_presentations() {
  assert_eq(format!("{}", 2.5).as_str(), "2.5");
  assert_eq(format!("{:.2}", 1.0 / 3.0).as_str(), "0.33");
  assert_eq(format!("{:.0}", 2.5).as_str(), "2");
  assert_eq(format!("{:08.3}", -3.14159).as_str(), "-003.142");
  assert_eq(format!("{:+.1}", 2.25).as_str(), "+2.2");
  assert_eq(format!("{:e}", 1000.0).as_str(), "1e3");
  assert_eq(format!("{:E}", 0.00012).as_str(), "1.2E-4");
  assert_eq(format!("{:?}", -0.0).as_str(), "-0.0");
  assert_eq(format!("{:?}", 1.5).as_str(), "1.5");
}

test func format_applies_developer_presentations() {
  assert_eq(format!("{:?}", "t\tx").as_str(), "\"t\\tx\"");
  assert_eq(format!("{:?}", 'x').as_str(), "'x'");
  assert_eq(format!("{:?}", '\n').as_str(), "'\\n'");
  assert_eq(format!("{:?}", true).as_str(), "true");
  assert_eq(format!("{:?}", ()).as_str(), "()");
  assert_eq(format!("{:?}", Option::Some(1)).as_str(), "Some(1)");
  assert_eq(format!("{:?}", Option::<i32>::None).as_str(), "None");
  assert_eq(format!("{:?}", Result::<i32, i32>::Ok(1)).as_str(), "Ok(1)");
  assert_eq(format!("{:?}", Result::<i32, i32>::Err(2)).as_str(), "Err(2)");
  assert_eq(format!("{:?}", (1, "two")).as_str(), "(1, \"two\")");
  assert_eq(format!("{:?}", '🦀').as_str(), "'🦀'");

  let values: [i32; 3] = [1, 2, 3];
  assert_eq(format!("{:?}", &values[..]).as_str(), "[1, 2, 3]");
}

test func format_applies_owned_containers_and_user_presentations() {
  let mut numbers: Vec<i32> = Vec::new();
  numbers.push(1);
  numbers.push(2);
  assert_eq(format!("{}", numbers).as_str(), "[1, 2]");
  assert_eq(format!("{:?}", numbers).as_str(), "[1, 2]");

  let money = Money { cents: 100 };
  assert_eq(format!("{}", money).as_str(), "100");
  assert_eq(format!("{:?}", money).as_str(), "Money { cents: 100 }");
  assert_eq(format!("{:>7}", money).as_str(), "    100");

  let owned = format!("hello");
  assert_eq(format!("{}", owned).as_str(), "hello");
  assert_eq(format!("{:?}", owned).as_str(), "\"hello\"");
}

test func format_truncates_text_by_character_never_mid_codepoint() {
  assert_eq(format!("{:.2}", "abcdef").as_str(), "ab");
  assert_eq(format!("{:.2}", "a🦀b").as_str(), "a🦀");
  assert_eq(format!("{:.1}", "🦀b").as_str(), "🦀");
  assert_eq(format!("{:.0}", "🦀b").as_str(), "");
}

test func format_evaluates_each_argument_once_in_source_order() {
  let mut counter: i32 = 0;
  let once = format!("{0}-{1}-{0}", tick(&mut counter), tick(&mut counter));
  assert_eq(once.as_str(), "1-2-1");
  assert_eq(counter, 2);

  counter = 0;
  let reversed = format!("{1} {0}", tick(&mut counter), tick(&mut counter));
  assert_eq(reversed.as_str(), "2 1");
  assert_eq(counter, 2);

  counter = 0;
  let named = format!("{a}{a}{b}", a = tick(&mut counter), b = tick(&mut counter));
  assert_eq(named.as_str(), "112");
  assert_eq(counter, 2);
}

test func write_emits_the_exact_message() {
  let mut storage: [u8; 32] = [0u8; 32];
  let mut sink = FixedBuffer::new(&mut storage[..]);

  match write!(&mut sink, "{} {:.1}", 1, 2.5) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("write must succeed"),
  }
  assert_eq(sink.as_str().unwrap(), "1 2.5");
  assert_eq(sink.len(), 5);

  match write!(&mut sink, "") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("an empty message must write nothing"),
  }
  assert_eq(sink.as_str().unwrap(), "1 2.5");
}

test func writeln_appends_one_newline_even_when_the_message_ends_with_one() {
  let mut storage: [u8; 16] = [0u8; 16];
  let mut sink = FixedBuffer::new(&mut storage[..]);

  match writeln!(&mut sink, "{}", 7) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("writeln must succeed"),
  }
  assert_eq(sink.as_str().unwrap(), "7\n");

  match writeln!(&mut sink, "x\n") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("writeln must accept a trailing newline"),
  }
  assert_eq(sink.as_str().unwrap(), "7\nx\n\n");
  assert_eq(sink.len(), 5);

  sink.clear();
  match writeln!(&mut sink) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("an empty writeln must write the newline"),
  }
  assert_eq(sink.as_str().unwrap(), "\n");
}

test func write_reports_a_sink_failure_and_keeps_the_bytes_before_it() {
  let mut storage: [u8; 4] = [0u8; 4];
  let mut sink = FixedBuffer::new(&mut storage[..]);

  match write!(&mut sink, "ab{}cd", 12345) {
    Result::Ok(_) => panic("a value larger than the buffer must fail"),
    Result::Err(Error::WriteFailed) => {}
    Result::Err(_) => panic("the sink reports a failed write"),
  }
  assert_eq(sink.as_str().unwrap(), "ab");
}

test func write_reports_an_unsupported_specification_as_a_value() {
  let mut storage: [u8; 16] = [0u8; 16];
  let mut sink = FixedBuffer::new(&mut storage[..]);

  match write!(&mut sink, "{:.2}", 42) {
    Result::Ok(_) => panic("precision does not apply to integers"),
    Result::Err(Error::UnsupportedSpec) => {}
    Result::Err(_) => panic("an unsupported spec is reported as such"),
  }
  assert(sink.is_empty());

  // A container rejects a specification its elements cannot honour.
  let mut numbers: Vec<i32> = Vec::new();
  numbers.push(1);
  match write!(&mut sink, "{:.1}", numbers) {
    Result::Ok(_) => panic("precision does not apply to a container"),
    Result::Err(Error::UnsupportedSpec) => {}
    Result::Err(_) => panic("an unsupported spec is reported as such"),
  }
  assert(sink.is_empty());
}

test func write_evaluates_the_sink_expression_once() {
  let mut counter: i32 = 0;
  let mut storage: [u8; 16] = [0u8; 16];
  let mut sink = FixedBuffer::new(&mut storage[..]);

  match write!(pick(&mut counter, &mut sink), "a") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("write must succeed"),
  }
  match writeln!(pick(&mut counter, &mut sink), "b") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("writeln must succeed"),
  }
  assert_eq(counter, 2);
  assert_eq(sink.as_str().unwrap(), "ab\n");
}

test func format_accepts_the_documented_maximum_number_of_arguments() {
  let text = format!(
    "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
    11,
    12,
    13,
    14,
    15,
    16,
    17,
    18,
    19,
    20,
    21,
    22,
    23,
    24,
    25,
    26,
    27,
    28,
    29,
    30,
    31,
    32,
  );
  assert_eq(
    text.as_str(),
    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32",
  );
}
