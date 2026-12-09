//! Structured logging.
//!
//! A caller emits a typed record: a level, a target, the invocation's source
//! location, an optional timestamp, a formatted message, and its named fields.
//! A `Logger` decides what to do with it; `Terminal` and `Json` are the
//! standard backends, and `Multi` and `Filtered` compose them.
//!
//! The design keeps logging off the allocator and off the formatting grammar:
//! the message is a borrowed `Message` view, a field is a borrowed `Field`
//! view, and a backend writes straight into its sink. A record is valid only
//! for the duration of one `log` call, so a backend that defers output must
//! render it into its own storage first.
//!
//! # Installing a logger
//!
//! ```seal
//! use std::io::Stdout;
//! use std::log::LevelFilter;
//! use std::log::Terminal;
//! use std::log::set_logger;
//! use std::log::set_max_level;
//!
//! func main() -> i32 {
//!   let mut terminal = Terminal::new(Stdout::new());
//!   match set_logger(&mut terminal) {
//!     Result::Ok(_) => set_max_level(LevelFilter::Info),
//!     Result::Err(_) => return 1,
//!   }
//!   info!("started on port {port}", port = 8080);
//!   0
//! }
//! ```
//!
//! The installed logger is borrowed, not owned: it must outlive every log
//! call, so a `main` local or a `static` is safe while a logger owned by an
//! inner scope must not be installed. There is one slot per process and no
//! thread synchronization, because the language has no threads; `set_logger`
//! installs once and reports the second attempt as `SetLoggerError`.
//!
//! This module belongs to the hosted `std` package: it reads the clock and
//! writes to a sink, neither of which a freestanding target has.
module log;

use core::fmt::Field;
use core::fmt::Message;
use core::option::Option;
use core::result::Result;
use core::source::Location;
use core::time::Timestamp;
use time::now;

/// One record handed to a logger.
///
/// The record borrows its message and fields, so it is valid only for the
/// duration of the `log` call that received it. `timestamp` is present exactly
/// when the logger asked for time through `Logger::wants_time`.
public struct Record {
  /// The severity of the event.
  public level: Level,
  /// The module or file the event is attributed to.
  public target: *str,
  /// Where the logging call was written.
  public location: Location,
  /// The moment the record was emitted, when the logger wanted it.
  public timestamp: Option<Timestamp>,
  /// The formatted message.
  public message: Message,
  /// The named fields of the message, in source order.
  public fields: *[Field],
}

/// A logging backend.
///
/// `log` never panics on a failed write: a backend stores the failure and the
/// record is lost, so a full pipe or a closed file cannot turn the error path
/// into a crash.
public trait Logger {
  /// Reports whether the backend accepts `level` for `target`.
  ///
  /// The default accepts everything the global gate let through. A backend
  /// with its own filter — `Filtered` — narrows it here.
  func enabled(self: *Self, level: Level, target: *str) -> bool {
    true
  }

  /// Reports whether the backend renders a timestamp.
  ///
  /// The clock is read only when this returns `true`, so a backend that never
  /// prints time pays nothing for it.
  func wants_time(self: *Self) -> bool {
    false
  }

  /// Writes one record.
  func log(self: *mut Self, record: *Record);
}

/// The logger slot already holds a logger.
///
/// The installed logger cannot be replaced or removed: replacing it would
/// break the borrow that keeps it alive for every log call.
public struct SetLoggerError {}

/// The installed logger, or `Option::None` before `set_logger` runs.
///
/// The slot keeps the raw pointer so it can live in a static; `emit` restores
/// the safe view for the duration of the call.
static mut SLOT: Option<*raw mut dyn Logger> = Option::None;

/// The global gate, which no backend can widen.
static mut MAX_LEVEL: LevelFilter = LevelFilter::Info;

/// Installs `logger` for the rest of the process.
///
/// The logger is borrowed: the caller keeps ownership and must keep it alive
/// until the program ends. The second call reports `SetLoggerError` instead of
/// replacing the first logger, so a library cannot silently steal logging from
/// its caller.
public func set_logger(logger: *mut dyn Logger) -> Result<(), SetLoggerError> {
  unsafe {
    match SLOT {
      Option::Some(_) => Result::Err(SetLoggerError {}),
      Option::None => {
        SLOT = Option::Some(logger as *raw mut dyn Logger);
        Result::Ok(())
      }
    }
  }
}

/// Sets the global gate.
///
/// This is the cheapest filter: it is checked before any argument is
/// evaluated, so a disabled level costs one comparison. `Off` disables every
/// level even when a backend would accept it.
public func set_max_level(level: LevelFilter) {
  unsafe {
    MAX_LEVEL = level;
  }
}

/// Returns the global gate. It is `Info` before `set_max_level` runs.
public func max_level() -> LevelFilter {
  unsafe { MAX_LEVEL }
}

/// Reports whether a record at `level` for `target` would be written.
///
/// The answer is the global gate and the installed logger's own filter. A
/// logging macro asks this before evaluating its arguments; `emit` asks again
/// because a direct caller can bypass the macro.
public func enabled(level: Level, target: *str) -> bool {
  if !max_level().allows(level) {
    return false;
  }
  unsafe {
    match SLOT {
      Option::Some(raw) => {
        let logger: *mut dyn Logger = raw_view(raw);
        logger.enabled(level, target)
      }
      Option::None => false,
    }
  }
}

/// Hands a record to the installed logger.
///
/// Nothing happens without an installed logger or when the gates are shut. The
/// clock is read only when the backend wants a timestamp.
public func emit(
  level: Level,
  target: *str,
  location: Location,
  message: Message,
  fields: *[Field],
) {
  if !enabled(level, target) {
    return;
  }
  unsafe {
    match SLOT {
      Option::Some(raw) => {
        let logger: *mut dyn Logger = raw_view(raw);
        let timestamp = if logger.wants_time() {
          Option::Some(now())
        } else {
          Option::None
        };
        let record = Record {
          level: level,
          target: target,
          location: location,
          timestamp: timestamp,
          message: message,
          fields: fields,
        };
        logger.log(&record);
      }
      Option::None => {}
    }
  }
}

/// Runs `body` with `logger` installed and restores the previous logger after.
///
/// This is the testing and scoped-logging entry point: it bypasses
/// `SetLoggerError` because the slot is saved and restored, so the installed
/// logger is guaranteed to be back when the body returns. The call is not
/// reentrant and not thread safe; nesting it works because each call restores
/// the slot it found.
public func with_logger<L: Logger, R, F: FnOnce() -> R>(logger: *mut L, body: F) -> R {
  let erased: *mut dyn Logger = logger;
  let saved = unsafe { SLOT };
  unsafe {
    SLOT = Option::Some(erased as *raw mut dyn Logger);
  }
  let result = body();
  unsafe {
    SLOT = saved;
  }
  result
}
