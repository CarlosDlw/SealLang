//! Configuration a package declares for a macro.
//!
//! The invoking package owns the table; a macro sees only the values its own
//! name declares, and only through these accessors. A list is walked one element
//! at a time, so a configuration value never carries a table or an opaque
//! rendering.

module supermacro::config;

use core::option::Option;
use supermacro::raw::config_get;
use supermacro::raw::config_keys;
use supermacro::raw::query_config_at;
use supermacro::raw::query_config_bool;
use supermacro::raw::query_config_int;
use supermacro::raw::query_config_kind;
use supermacro::raw::query_config_len;
use supermacro::raw::query_config_text;
use supermacro::raw::query_kind;

/// One declared configuration value.
public struct Config {
  handle: usize,
}

impl Copy for Config {}

impl Config {
  /// Wraps the answer a kernel operation returned.
  public func from_handle(handle: usize) -> Config {
    Config { handle: handle }
  }

  /// Returns the stable kind tag.
  ///
  /// `0` text, `1` integer, `2` boolean, `3` list.
  @macro_helper
  public func kind(self: *Config) -> usize {
    query_config_kind((*self).handle)
  }

  /// Returns the value as text, or nothing for another kind.
  @macro_helper
  public func as_text(self: *Config) -> Option<*str> {
    if (*self).kind() == 0 {
      Option::Some(query_config_text((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the value as a signed integer, or nothing for another kind.
  @macro_helper
  public func as_int(self: *Config) -> Option<i128> {
    if (*self).kind() == 1 {
      Option::Some(query_config_int((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the value as a boolean, or nothing for another kind.
  @macro_helper
  public func as_bool(self: *Config) -> Option<bool> {
    if (*self).kind() == 2 {
      Option::Some(query_config_bool((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the number of elements in a list, and zero for another kind.
  @macro_helper
  public func len(self: *Config) -> usize {
    if (*self).kind() == 3 {
      query_config_len((*self).handle)
    } else {
      0
    }
  }

  /// Returns one element of a list, or nothing when the index is past the end.
  @macro_helper
  public func at(self: *Config, index: usize) -> Option<Config> {
    if (*self).kind() == 3 && index < (*self).len() {
      Option::Some(Config::from_handle(
        query_config_at((*self).handle, index),
      ))
    } else {
      Option::None
    }
  }
}

/// Returns one declared configuration value, or nothing when it is absent.
@macro_helper
public func get(key: *str) -> Option<Config> {
  let answer = config_get(key);
  // `21` is the configuration answer kind; an error answer is not a value.
  if query_kind(answer) == 21 {
    Option::Some(Config::from_handle(answer))
  } else {
    Option::None
  }
}

/// Returns the declared configuration keys, sorted.
@macro_helper
public func keys() -> Config {
  Config::from_handle(config_keys())
}
