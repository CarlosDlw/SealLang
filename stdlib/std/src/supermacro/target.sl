//! The target a build produces for.
//!
//! These facts are fixed by the compiler invocation, not by the machine that
//! runs the build. A macro may branch on them; changing the target changes the
//! expansion.

module supermacro::target;

use supermacro::raw::target_arch;
use supermacro::raw::target_endian;
use supermacro::raw::target_os;
use supermacro::raw::target_pointer_width;
use supermacro::raw::target_triple;

/// Returns the target operating system, such as `linux`.
@macro_helper
public func os() -> *str {
  target_os()
}

/// Returns the target architecture, such as `x86_64`.
@macro_helper
public func arch() -> *str {
  target_arch()
}

/// Returns the full target triple.
@macro_helper
public func triple() -> *str {
  target_triple()
}

/// Returns the pointer width in bits.
@macro_helper
public func pointer_width() -> usize {
  target_pointer_width()
}

/// Returns `0` for little-endian and `1` for big-endian targets.
@macro_helper
public func endian() -> usize {
  target_endian()
}
