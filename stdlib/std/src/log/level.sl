module log;

use core::option::Option;

/// A severity level, ordered from most to least severe.
///
/// The declaration order is the conventional printing order, not the
/// comparison order: `rank` is the scale every filter compares on, so `Error`
/// is the most severe and `Trace` the most verbose.
public enum Level {
  /// A failure the program cannot continue past.
  Error,
  /// A recoverable anomaly.
  Warn,
  /// A milestone of normal operation.
  Info,
  /// Detail useful while developing.
  Debug,
  /// Per-step detail that is expensive to produce.
  Trace,
}

impl Copy for Level {}

impl Level {
  /// Returns the severity on a scale from `1` (`Error`) to `5` (`Trace`).
  ///
  /// A level is enabled when its rank is at most the filter's rank, so a
  /// filter that enables `Info` enables `Warn` and `Error` as well.
  public func rank(self: *Level) -> u8 {
    match self {
      Level::Error => 1,
      Level::Warn => 2,
      Level::Info => 3,
      Level::Debug => 4,
      Level::Trace => 5,
    }
  }

  /// Returns the uppercase label the terminal backend prints.
  public func label(self: *Level) -> *str {
    match self {
      Level::Error => "ERROR",
      Level::Warn => "WARN",
      Level::Info => "INFO",
      Level::Debug => "DEBUG",
      Level::Trace => "TRACE",
    }
  }

  /// Returns the lowercase name structured output stores.
  public func name(self: *Level) -> *str {
    match self {
      Level::Error => "error",
      Level::Warn => "warn",
      Level::Info => "info",
      Level::Debug => "debug",
      Level::Trace => "trace",
    }
  }

  /// Returns the filter that enables exactly this level and the more severe
  /// ones.
  public func filter(self: *Level) -> LevelFilter {
    match self {
      Level::Error => LevelFilter::Error,
      Level::Warn => LevelFilter::Warn,
      Level::Info => LevelFilter::Info,
      Level::Debug => LevelFilter::Debug,
      Level::Trace => LevelFilter::Trace,
    }
  }
}

/// The cheapest global gate: the most verbose level a logger accepts.
///
/// `Off` disables every level. A filter keeps the same scale, so
/// `LevelFilter::Info` enables `Error`, `Warn`, and `Info`.
public enum LevelFilter {
  /// Nothing is enabled.
  Off,
  /// Only `Error`.
  Error,
  /// `Error` and `Warn`.
  Warn,
  /// `Error`, `Warn`, and `Info`.
  Info,
  /// Everything except `Trace`.
  Debug,
  /// Every level.
  Trace,
}

impl Copy for LevelFilter {}

impl LevelFilter {
  /// Returns the filter's rank, `0` for `Off` through `5` for `Trace`.
  public func rank(self: *LevelFilter) -> u8 {
    match self {
      LevelFilter::Off => 0,
      LevelFilter::Error => 1,
      LevelFilter::Warn => 2,
      LevelFilter::Info => 3,
      LevelFilter::Debug => 4,
      LevelFilter::Trace => 5,
    }
  }

  /// Returns the most verbose level the filter enables.
  ///
  /// `Option::None` means nothing is enabled.
  public func level(self: *LevelFilter) -> Option<Level> {
    match self {
      LevelFilter::Off => Option::None,
      LevelFilter::Error => Option::Some(Level::Error),
      LevelFilter::Warn => Option::Some(Level::Warn),
      LevelFilter::Info => Option::Some(Level::Info),
      LevelFilter::Debug => Option::Some(Level::Debug),
      LevelFilter::Trace => Option::Some(Level::Trace),
    }
  }

  /// Returns the uppercase label, including `OFF`.
  public func label(self: *LevelFilter) -> *str {
    match self {
      LevelFilter::Off => "OFF",
      LevelFilter::Error => "ERROR",
      LevelFilter::Warn => "WARN",
      LevelFilter::Info => "INFO",
      LevelFilter::Debug => "DEBUG",
      LevelFilter::Trace => "TRACE",
    }
  }

  /// Reports whether the filter enables `level`.
  public func allows(self: *LevelFilter, level: Level) -> bool {
    level.rank() <= self.rank()
  }

  /// Reads a level or a filter name, ignoring case and surrounding whitespace.
  ///
  /// `Option::None` means the text names neither, which a filter parser reports
  /// as an unknown level.
  public func parse(text: *str) -> Option<LevelFilter> {
    let name = text.trim();
    if name.eq_ignore_ascii_case("off") {
      Option::Some(LevelFilter::Off)
    } else if name.eq_ignore_ascii_case("error") {
      Option::Some(LevelFilter::Error)
    } else if name.eq_ignore_ascii_case("warn") {
      Option::Some(LevelFilter::Warn)
    } else if name.eq_ignore_ascii_case("info") {
      Option::Some(LevelFilter::Info)
    } else if name.eq_ignore_ascii_case("debug") {
      Option::Some(LevelFilter::Debug)
    } else if name.eq_ignore_ascii_case("trace") {
      Option::Some(LevelFilter::Trace)
    } else {
      Option::None
    }
  }
}
