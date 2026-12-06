//! Declared build-machine environment.
//!
//! A macro never reads the process environment directly. The invoking package
//! declares each name it allows, with a default, and this module exposes only
//! those names. The declaration is what makes the read reproducible.

module supermacro::env;

use core::option::Option;
use supermacro::raw::env_get;
use supermacro::raw::query_kind;
use supermacro::raw::query_text;

/// Returns one declared environment value, or nothing when the package does not
/// declare it.
@macro_helper
public func get(name: *str) -> Option<*str> {
  let answer = env_get(name);
  // `22` is the text answer kind; an error answer is not a value.
  if query_kind(answer) == 22 {
    Option::Some(query_text(answer))
  } else {
    Option::None
  }
}
