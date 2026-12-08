//! Declared source reads.
//!
//! A macro can read a source file that is already part of the invoking package's
//! build. The path is relative to the package root and the read must be part of
//! the authority the macro declared. The text is the file's decoded contents;
//! the contents are part of the expansion's inputs. Arbitrary package assets are
//! not readable through this capability.

module supermacro::source;

use core::option::Option;
use supermacro::raw::query_kind;
use supermacro::raw::query_text;
use supermacro::raw::source_read;

/// Reads one source file that is already part of the invoking package's build,
/// or nothing when the file is missing, outside the package, or not in the
/// build.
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
