//! Reportable errors and error chains.
//!
//! The trait belongs to `core`: it needs only formatting and `Option`, so a
//! package without an allocator or operating system can describe failures and
//! walk their causes.

module error;

use fmt::{Developer, Format, Human};
use option::Option;

/// A reportable error that may expose an underlying cause.
///
/// Errors support both user-facing and developer-facing formatting. The
/// optional source is borrowed for the same lifetime as the error, so walking
/// an error chain cannot outlive the value that owns it.
public trait Error<'a>: Format<Developer> + Format<Human> {
  /// Returns the underlying cause, if this error wraps another error.
  func source(self: *'a Self) -> Option<*'a dyn Error<'a>> {
    Option::None
  }
}
