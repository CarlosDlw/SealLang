// Coverage for the logging surface: level ordering, filter parsing and
// matching, the logger slot, and the human-readable backend.

use core::fmt::Argument;
use core::fmt::Field;
use core::fmt::Hole;
use core::fmt::Message;
use core::fmt::Spec;
use core::source::location;
use core::time::Timestamp;
use std::io::FixedBuffer;
use std::log::Filter;
use std::log::FilterErrorKind;
use std::log::Level;
use std::log::LevelFilter;
use std::log::Record;
use std::log::Terminal;
use std::log::emit;
use std::log::enabled;
use std::log::max_level;
use std::log::set_logger;
use std::log::set_max_level;
use std::log::with_logger;

/// Writes one untimed record with a single hole to `terminal`.
///
/// The hole table and the argument table stay in this frame for the whole
/// call, which is the contract every message view has.
func log_hole(
  terminal: *mut Terminal<FixedBuffer>,
  level: Level,
  target: *str,
  literal: *str,
  start: usize,
  end: usize,
  value: *str,
) {
  let holes = [Hole {
    start: start,
    end: end,
    argument: 0,
    spec: Spec::default(),
  }];
  let arguments = [Argument::human(&value)];
  let message = Message {
    literal: literal,
    holes: &holes[..],
    arguments: &arguments[..],
  };
  let fields: [Field; 0] = [];
  let record = Record {
    level: level,
    target: target,
    location: location(),
    timestamp: Option::None,
    message: message,
    fields: &fields[..],
  };
  (*terminal).log(&record);
}

/// Writes one untimed record with a text-only message to `terminal`.
func log_text(
  terminal: *mut Terminal<FixedBuffer>,
  level: Level,
  target: *str,
  literal: *str,
) {
  let holes: [Hole; 0] = [];
  let arguments: [Argument; 0] = [];
  let message = Message {
    literal: literal,
    holes: &holes[..],
    arguments: &arguments[..],
  };
  let fields: [Field; 0] = [];
  let record = Record {
    level: level,
    target: target,
    location: location(),
    timestamp: Option::None,
    message: message,
    fields: &fields[..],
  };
  (*terminal).log(&record);
}

test func levels_order_from_error_to_trace() {
  assert_eq(Level::Error.rank(), 1);
  assert_eq(Level::Warn.rank(), 2);
  assert_eq(Level::Info.rank(), 3);
  assert_eq(Level::Debug.rank(), 4);
  assert_eq(Level::Trace.rank(), 5);
  assert_eq(LevelFilter::Off.rank(), 0);
  assert_eq(LevelFilter::Info.rank(), 3);
}

test func a_filter_enables_its_level_and_the_more_severe_ones() {
  assert(LevelFilter::Info.allows(Level::Error));
  assert(LevelFilter::Info.allows(Level::Info));
  assert(!LevelFilter::Info.allows(Level::Debug));
  assert(!LevelFilter::Off.allows(Level::Error));
  assert(LevelFilter::Trace.allows(Level::Trace));
  assert_eq(LevelFilter::Info.label(), "INFO");
  assert_eq(LevelFilter::Off.label(), "OFF");
  assert_eq(Level::Warn.name(), "warn");
  assert_eq(Level::Warn.label(), "WARN");
}

test func a_filter_parses_the_default_level_and_directives() {
  let filter = Filter::parse("debug, app=warn, app::db::pool=off").unwrap();
  assert_eq(filter.default_level(), LevelFilter::Debug);
  assert_eq(filter.directive_count(), 2);
  assert(filter.enabled(Level::Debug, "other"));
  assert(filter.enabled(Level::Warn, "app"));
  assert(!filter.enabled(Level::Info, "app"));
  assert(filter.enabled(Level::Warn, "app::db"));
  assert(!filter.enabled(Level::Debug, "app::db"));
  assert(!filter.enabled(Level::Error, "app::db::pool"));
}

test func a_filter_matches_a_prefix_on_a_segment_boundary() {
  let filter = Filter::parse("info,app=debug").unwrap();
  assert(filter.enabled(Level::Debug, "app"));
  assert(filter.enabled(Level::Debug, "app::db"));
  assert(filter.enabled(Level::Debug, "app/db.rs"));
  assert(!filter.enabled(Level::Debug, "apple"));
  assert(!filter.enabled(Level::Debug, "my_app"));
}

test func a_filter_without_a_bare_level_enables_only_its_directives() {
  let filter = Filter::parse("app=info").unwrap();
  assert_eq(filter.default_level(), LevelFilter::Off);
  assert(filter.enabled(Level::Info, "app"));
  assert(!filter.enabled(Level::Error, "other"));
}

test func a_filter_ignores_empty_entries() {
  let filter = Filter::parse(" info , app = warn ").unwrap();
  assert_eq(filter.default_level(), LevelFilter::Info);
  assert_eq(filter.directive_count(), 1);
  assert_eq(Filter::parse("").unwrap().default_level(), LevelFilter::Off);
}

test func a_filter_reports_the_offending_entry() {
  match Filter::parse("=debug") {
    Result::Ok(_) => panic("an empty prefix must be rejected"),
    Result::Err(error) => assert(error.kind == FilterErrorKind::EmptyPrefix),
  }
  match Filter::parse("app=") {
    Result::Ok(_) => panic("an empty level must be rejected"),
    Result::Err(error) => {
      assert(error.kind == FilterErrorKind::EmptyLevel);
      assert_eq(error.offset, 4);
    }
  }
  match Filter::parse("info,app=loud") {
    Result::Ok(_) => panic("an unknown level must be rejected"),
    Result::Err(error) => {
      assert(error.kind == FilterErrorKind::UnknownLevel);
      assert_eq(error.offset, 9);
    }
  }
  match Filter::parse("app=info,app=debug") {
    Result::Ok(_) => panic("a repeated prefix must be rejected"),
    Result::Err(error) => {
      assert(error.kind == FilterErrorKind::DuplicatePrefix);
      assert_eq(error.offset, 9);
    }
  }
  match Filter::parse("info,debug") {
    Result::Ok(_) => panic("a repeated default level must be rejected"),
    Result::Err(error) => assert(error.kind == FilterErrorKind::DuplicateLevel),
  }
}

test func a_filter_rejects_more_directives_than_it_holds() {
  let text =
    "d0=info,d1=info,d2=info,d3=info,d4=info,d5=info,d6=info,d7=info,\
     d8=info,d9=info,d10=info,d11=info,d12=info,d13=info,d14=info,d15=info,d16=info";
  match Filter::parse(text) {
    Result::Ok(_) => panic("seventeen directives must be rejected"),
    Result::Err(error) => assert(error.kind == FilterErrorKind::TooManyDirectives),
  }
}

test func a_terminal_writes_the_documented_line_shape() {
  let mut storage: [u8; 128] = [0u8; 128];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  log_hole(&mut terminal, Level::Warn, "app::db", "value {}", 6, 8, "42");
  assert_eq(
    terminal.into_sink().as_str().unwrap(),
    "WARN app::db: value 42\n",
  );
}

test func a_terminal_escapes_values_and_not_literal_text() {
  let mut storage: [u8; 128] = [0u8; 128];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  log_hole(&mut terminal, Level::Info, "t", "a\nb {}", 4, 6, "x\ty\\z\u{1}");
  assert_eq(
    terminal.into_sink().as_str().unwrap(),
    "INFO t: a\nb x\\ty\\\\z\\x01\n",
  );
}

test func a_terminal_renders_named_fields() {
  let mut storage: [u8; 128] = [0u8; 128];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  let value = "value";
  let holes = [Hole {
    start: 0,
    end: 5,
    argument: 0,
    spec: Spec::default(),
  }];
  let arguments = [Argument::human(&value)];
  let message = Message {
    literal: "{key}",
    holes: &holes[..],
    arguments: &arguments[..],
  };
  let fields = [Field {
    start: 1,
    end: 4,
    value: Argument::human(&value),
  }];
  let record = Record {
    level: Level::Info,
    target: "t",
    location: location(),
    timestamp: Option::None,
    message: message,
    fields: &fields[..],
  };
  terminal.log(&record);
  assert_eq(
    terminal.into_sink().as_str().unwrap(),
    "INFO t: value key=value\n",
  );
}

test func a_terminal_prefixes_the_record_timestamp() {
  let mut storage: [u8; 128] = [0u8; 128];
  let mut terminal = Terminal::new(FixedBuffer::new(&mut storage[..]));
  assert(terminal.wants_time());
  let holes: [Hole; 0] = [];
  let arguments: [Argument; 0] = [];
  let message = Message {
    literal: "hello",
    holes: &holes[..],
    arguments: &arguments[..],
  };
  let fields: [Field; 0] = [];
  let record = Record {
    level: Level::Info,
    target: "t",
    location: location(),
    timestamp: Option::Some(Timestamp::from_unix(0, 0).unwrap()),
    message: message,
    fields: &fields[..],
  };
  terminal.log(&record);
  assert_eq(
    terminal.into_sink().as_str().unwrap(),
    "1970-01-01T00:00:00.000Z INFO t: hello\n",
  );
}

test func a_backend_that_does_not_want_time_reads_no_clock() {
  let mut storage: [u8; 32] = [0u8; 32];
  let terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  assert(!terminal.wants_time());
}

test func the_global_gate_silences_a_level_before_the_record_is_built() {
  let mut storage: [u8; 32] = [0u8; 32];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut terminal, || {
    set_max_level(LevelFilter::Error);
    assert(!enabled(Level::Info, "app"));
    let holes: [Hole; 0] = [];
    let arguments: [Argument; 0] = [];
    let message = Message {
      literal: "x",
      holes: &holes[..],
      arguments: &arguments[..],
    };
    let fields: [Field; 0] = [];
    emit(Level::Info, "app", location(), message, &fields[..]);
  });
  assert_eq(terminal.into_sink().len(), 0);
}

test func the_installed_logger_receives_the_record() {
  let mut storage: [u8; 64] = [0u8; 64];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut terminal, || {
    set_max_level(LevelFilter::Debug);
    assert(enabled(Level::Warn, "app"));
    let holes: [Hole; 0] = [];
    let arguments: [Argument; 0] = [];
    let message = Message {
      literal: "boom",
      holes: &holes[..],
      arguments: &arguments[..],
    };
    let fields: [Field; 0] = [];
    emit(Level::Warn, "app", location(), message, &fields[..]);
    assert(!enabled(Level::Trace, "app"));
  });
  assert_eq(terminal.into_sink().as_str().unwrap(), "WARN app: boom\n");
  set_max_level(LevelFilter::Info);
}

test func a_failed_write_is_stored_and_does_not_panic() {
  let mut storage: [u8; 8] = [0u8; 8];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  log_text(&mut terminal, Level::Info, "t", "a message that cannot fit");
  assert(terminal.last_error().is_some());
}

test func set_logger_installs_once() {
  let mut first_storage: [u8; 8] = [0u8; 8];
  let mut first = Terminal::new_without_timestamps(FixedBuffer::new(&mut first_storage[..]));
  assert(set_logger(&mut first).is_ok());
  let mut second_storage: [u8; 8] = [0u8; 8];
  let mut second = Terminal::new_without_timestamps(FixedBuffer::new(&mut second_storage[..]));
  assert(set_logger(&mut second).is_err());
  assert(max_level().rank() >= 0);
}
