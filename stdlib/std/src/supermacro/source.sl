//! Declared source reads.
//!
//! A macro can read a file in the invoking package, but only a path inside the
//! package and only when the read is part of the authority it declared. The text
//! is the file's decoded contents; the contents are part of the expansion's
//! inputs.

module supermacro::source;

use core::option::Option;
use supermacro::raw::query_kind;
use supermacro::raw::query_text;
use supermacro::raw::source_read;

/// Reads one source file relative to the invoking package, or nothing when the
/// file is missing, outside the package, or not part of the build.
@macro_helper
public func read(path: *str) -> Option<*str> {
  let answer = source_read(path);
  // `22` is the text answer kind; an error answer is not a value.
  if query_kind(answer) == 22 {
    Option::Some(query_text(answer))
  } else {
    Option::None
  }
}
