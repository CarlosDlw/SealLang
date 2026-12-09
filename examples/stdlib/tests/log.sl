// Coverage for the logging surface: level ordering, filter parsing and
// matching, the logger slot, and the human-readable backend.

use core::fmt::Argument;
use core::fmt::Field;
use core::fmt::Hole;
use core::fmt::Message;
use core::fmt::Spec;
use core::source::Location;
use core::source::location;
use core::time::Timestamp;
use std::io::FixedBuffer;
use std::log::Filter;
use std::log::FilterErrorKind;
use std::log::Filtered;
use std::log::Json;
use std::log::Level;
use std::log::LevelFilter;
use std::log::Multi;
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

test func a_json_record_is_one_object_with_every_member() {
  let mut storage: [u8; 256] = [0u8; 256];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  let holes: [Hole; 0] = [];
  let arguments: [Argument; 0] = [];
  let fields: [Field; 0] = [];
  let record = Record {
    level: Level::Warn,
    target: "app",
    location: Location {
      file: "src/main.sl",
      line: 7,
      column: 3,
    },
    timestamp: Option::None,
    message: Message {
      literal: "boom",
      holes: &holes[..],
      arguments: &arguments[..],
    },
    fields: &fields[..],
  };
  json.log(&record);
  assert_eq(
    json.into_sink().as_str().unwrap(),
    "{\"level\":\"warn\",\"target\":\"app\",\"file\":\"src/main.sl\",\"line\":7,\"column\":3,\"message\":\"boom\"}\n",
  );
}

test func a_json_record_carries_its_timestamp() {
  let mut storage: [u8; 256] = [0u8; 256];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  let holes: [Hole; 0] = [];
  let arguments: [Argument; 0] = [];
  let fields: [Field; 0] = [];
  let record = Record {
    level: Level::Info,
    target: "t",
    location: Location {
      file: "f",
      line: 1,
      column: 1,
    },
    timestamp: Option::Some(Timestamp::from_unix(951_782_400, 0).unwrap()),
    message: Message {
      literal: "x",
      holes: &holes[..],
      arguments: &arguments[..],
    },
    fields: &fields[..],
  };
  json.log(&record);
  assert_eq(
    json.into_sink().as_str().unwrap(),
    "{\"level\":\"info\",\"target\":\"t\",\"file\":\"f\",\"line\":1,\"column\":1,\"timestamp\":\"2000-02-29T00:00:00.000Z\",\"message\":\"x\"}\n",
  );
}

test func json_escapes_string_values() {
  let mut storage: [u8; 256] = [0u8; 256];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  let value = "a\"b\nc";
  let holes = [Hole {
    start: 2,
    end: 4,
    argument: 0,
    spec: Spec::default(),
  }];
  let arguments = [Argument::human(&value)];
  let fields: [Field; 0] = [];
  let record = Record {
    level: Level::Info,
    target: "t",
    location: Location {
      file: "f",
      line: 1,
      column: 1,
    },
    timestamp: Option::None,
    message: Message {
      literal: "v {}",
      holes: &holes[..],
      arguments: &arguments[..],
    },
    fields: &fields[..],
  };
  json.log(&record);
  assert_eq(
    json.into_sink().as_str().unwrap(),
    "{\"level\":\"info\",\"target\":\"t\",\"file\":\"f\",\"line\":1,\"column\":1,\"message\":\"v a\\\"b\\nc\"}\n",
  );
}

test func json_writes_native_field_types() {
  let mut storage: [u8; 512] = [0u8; 512];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  let count = 42;
  let flag = true;
  let ratio = 1.5;
  let letter = 'x';
  let one = 1.0;
  let zero = 0.0;
  let broken = one / zero;
  let holes = [
    Hole { start: 0, end: 7, argument: 0, spec: Spec::default() },
    Hole { start: 8, end: 14, argument: 1, spec: Spec::default() },
    Hole { start: 15, end: 22, argument: 2, spec: Spec::default() },
    Hole { start: 23, end: 31, argument: 3, spec: Spec::default() },
    Hole { start: 32, end: 37, argument: 4, spec: Spec::default() },
    Hole { start: 38, end: 46, argument: 5, spec: Spec::default() },
  ];
  let arguments = [
    Argument::human(&count),
    Argument::human(&flag),
    Argument::human(&ratio),
    Argument::human(&letter),
    Argument::lower_hex(&count),
    Argument::human(&broken),
  ];
  let fields = [
    Field { start: 1, end: 6, value: Argument::human(&count) },
    Field { start: 9, end: 13, value: Argument::human(&flag) },
    Field { start: 16, end: 21, value: Argument::human(&ratio) },
    Field { start: 24, end: 30, value: Argument::human(&letter) },
    Field { start: 33, end: 36, value: Argument::lower_hex(&count) },
    Field { start: 39, end: 45, value: Argument::human(&broken) },
  ];
  let record = Record {
    level: Level::Info,
    target: "t",
    location: Location {
      file: "f",
      line: 1,
      column: 1,
    },
    timestamp: Option::None,
    message: Message {
      literal: "{count} {flag} {ratio} {letter} {hex} {broken}",
      holes: &holes[..],
      arguments: &arguments[..],
    },
    fields: &fields[..],
  };
  json.log(&record);
  assert_eq(
    json.into_sink().as_str().unwrap(),
    "{\"level\":\"info\",\"target\":\"t\",\"file\":\"f\",\"line\":1,\"column\":1,\"message\":\"42 true 1.5 x 2a inf\",\"count\":42,\"flag\":true,\"ratio\":1.5,\"letter\":\"x\",\"hex\":\"2a\",\"broken\":\"inf\"}\n",
  );
}

test func multi_fans_a_record_out_to_both_backends() {
  let mut left_storage: [u8; 64] = [0u8; 64];
  let mut right_storage: [u8; 64] = [0u8; 64];
  let left = Terminal::new_without_timestamps(FixedBuffer::new(&mut left_storage[..]));
  let right = Terminal::new_without_timestamps(FixedBuffer::new(&mut right_storage[..]));
  let mut multi = Multi::new(left, right);
  with_logger(&mut multi, || {
    set_max_level(LevelFilter::Info);
    let holes: [Hole; 0] = [];
    let arguments: [Argument; 0] = [];
    let fields: [Field; 0] = [];
    let message = Message {
      literal: "fan",
      holes: &holes[..],
      arguments: &arguments[..],
    };
    emit(Level::Info, "app", location(), message, &fields[..]);
  });
  let parts = multi.into_parts();
  assert_eq(parts.0.into_sink().as_str().unwrap(), "INFO app: fan\n");
  assert_eq(parts.1.into_sink().as_str().unwrap(), "INFO app: fan\n");
}

test func filtered_narrows_the_wrapped_backend() {
  let mut storage: [u8; 64] = [0u8; 64];
  let inner = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  let mut filtered = Filtered::new(inner, Filter::parse("info,app=error").unwrap());
  assert(!filtered.enabled(Level::Info, "app::db"));
  assert(filtered.enabled(Level::Error, "app::db"));
  assert(filtered.enabled(Level::Info, "other"));

  let holes: [Hole; 0] = [];
  let arguments: [Argument; 0] = [];
  let fields: [Field; 0] = [];
  let record = Record {
    level: Level::Info,
    target: "app::db",
    location: location(),
    timestamp: Option::None,
    message: Message {
      literal: "dropped",
      holes: &holes[..],
      arguments: &arguments[..],
    },
    fields: &fields[..],
  };
  filtered.log(&record);
  assert_eq(filtered.into_logger().into_sink().len(), 0);
}

/// Counts one evaluation and returns the new count.
///
/// A level gate is proved by this side effect: a disabled macro must never call
/// it.
func count_evaluation(total: *mut i32) -> i32 {
  (*total) += 1;
  *total
}

test func info_macro_writes_the_default_target_and_its_fields() {
  set_max_level(LevelFilter::Info);
  let mut storage: [u8; 128] = [0u8; 128];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut terminal, || {
    info!("loaded {rows} rows in {ms} ms", rows = 12, ms = 3);
  });
  assert_eq(
    terminal.into_sink().as_str().unwrap(),
    "INFO stdlib: loaded 12 rows in 3 ms rows=12 ms=3\n",
  );
}

test func a_disabled_level_evaluates_no_argument() {
  let mut total = 0;
  let mut storage: [u8; 64] = [0u8; 64];
  let mut terminal = Terminal::new_without_timestamps(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut terminal, || {
    set_max_level(LevelFilter::Info);
    debug!("counted {value}", value = count_evaluation(&mut total));
    trace!("counted {value}", value = count_evaluation(&mut total));
  });
  assert_eq(total, 0);
  assert_eq(terminal.into_sink().len(), 0);

  let mut counted = 0;
  let mut trace_storage: [u8; 64] = [0u8; 64];
  let mut trace_terminal =
    Terminal::new_without_timestamps(FixedBuffer::new(&mut trace_storage[..]));
  with_logger(&mut trace_terminal, || {
    set_max_level(LevelFilter::Trace);
    debug!("counted {value}", value = count_evaluation(&mut counted));
  });
  assert_eq(counted, 1);
  assert_eq(trace_terminal.into_sink().as_str().unwrap(), "DEBUG stdlib: counted 1 value=1\n");
}

test func error_macro_uses_the_target_prefix() {
  set_max_level(LevelFilter::Error);
  let mut storage: [u8; 512] = [0u8; 512];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut json, || {
    error!(target: "db", "lost {code}", code = 42);
  });
  let text = json.into_sink().as_str().unwrap();
  assert(text.contains("\"level\":\"error\""));
  assert(text.contains("\"target\":\"db\""));
  assert(text.contains("\"message\":\"lost 42\""));
  assert(text.contains("\"code\":42"));
  assert(text.contains("\"file\":\""));
  assert(text.contains("log.sl\""));
  assert(!text.contains("formatting.sl"));
}

test func a_field_keeps_the_presentation_of_its_hole() {
  set_max_level(LevelFilter::Info);
  let mut storage: [u8; 512] = [0u8; 512];
  let mut json = Json::new(FixedBuffer::new(&mut storage[..]));
  with_logger(&mut json, || {
    info!(target: "t", "{code:x} shipped", code = 42);
  });
  let text = json.into_sink().as_str().unwrap();
  assert(text.contains("\"message\":\"2a shipped\""));
  assert(text.contains("\"code\":\"2a\""));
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
