//! Lexical filesystem paths.
//!
//! `Path` is a copied borrowed view over an `OsStr`; `PathBuf` owns an
//! `OsString` on the global allocator. Path operations are lexical and
//! platform-aware: separators, roots, drive letters, UNC prefixes, and
//! verbatim prefixes follow the target selected by `std::sys`. No operation
//! touches the filesystem.

module path;

use alloc::Allocator;
use core::cmp::Eq;
use core::cmp::PartialEq;
use core::convert::AsRef;
use core::convert::From;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Sign;
use core::fmt::Spec;
use core::fmt::ValueKind;
use core::option::Option;
use core::result::Result;
use ffi::OsStr;
use ffi::OsString;
use ffi::os_str_from_valid_bytes;
use string::String;
use sys::has_root;
use sys::is_absolute;
use vec::TryReserveError;

/// A borrowed, read-only filesystem path.
///
/// The view carries the same lifetime as the `OsStr` or `str` it was made
/// from. It is `Copy`; copying it copies only the view descriptor.
public struct Path {
  os: OsStr,
}

impl Copy for Path {}

internal func path_from_valid_bytes(bytes: *[u8]) -> Path {
  Path { os: os_str_from_valid_bytes(bytes) }
}

internal func path_bytes(path: *Path) -> *[u8] {
  (*path).os.as_bytes()
}

impl Path {
  /// Creates a path view from a Seal string.
  ///
  /// The resulting path borrows `value`.
  public func new(value: *str) -> Path {
    Path { os: OsStr::from_str(value) }
  }

  /// Creates a path view from an `OsStr`.
  ///
  /// The view copies the descriptor of `value`, not its bytes.
  public func from_os_str(value: *OsStr) -> Path {
    let os = *value;
    Path { os: os }
  }

  /// Returns the underlying OS string view.
  public func as_os_str(self: *Path) -> OsStr {
    (*self).os
  }

  internal func slice_path(self: *Path, start: usize, end: usize) -> Path {
    Path { os: (*self).os.slice_view(start, end) }
  }

  /// Returns the byte length of the path.
  public func len(self: *Path) -> usize {
    self.as_os_str().len()
  }

  /// Reports whether the path has no bytes.
  public func is_empty(self: *Path) -> bool {
    self.len() == 0
  }

  /// Reports whether the path is absolute for the target platform.
  ///
  /// On Unix this means it starts with `/`. On Windows it has a prefix and a
  /// root, or is a UNC share root or device namespace path.
  public func is_absolute(self: *Path) -> bool {
    is_absolute(path_bytes(self))
  }

  /// Reports whether the path has a root.
  ///
  /// A drive-relative Windows path such as `C:foo` has a prefix but no root.
  public func has_root(self: *Path) -> bool {
    has_root(path_bytes(self))
  }

  /// Returns an iterator over the lexical components.
  ///
  /// Repeated separators and trailing separators are ignored, `.` components
  /// are skipped except for a leading `.` of a relative path, and `..` is kept.
  public func components(self: *Path) -> Components {
    build_components(path_bytes(self))
  }

  func file_name_range(self: *Path) -> Option<ComponentRange> {
    match last_component_range(path_bytes(self)) {
      Option::Some(value) => {
        match value.kind {
          ComponentKind::Normal => Option::Some(value),
          _ => Option::None,
        }
      }
      Option::None => Option::None,
    }
  }

  /// Returns the path without its final component.
  ///
  /// Returns `Option::None` when the path is empty, rooted, or prefix-only. A
  /// single relative component has the empty path as its parent.
  public func parent(self: *Path) -> Option<Path> {
    let mut iterator = self.components();
    if !iterator.has_next() {
      return Option::None;
    }
    let mut previous_end = 0usize;
    let mut last_end = 0usize;
    let mut last_kind = ComponentKind::Normal;
    while iterator.has_next() {
      let component = iterator.next();
      previous_end = last_end;
      last_end = component.end;
      last_kind = component.kind;
    }
    match last_kind {
      ComponentKind::Prefix => Option::None,
      ComponentKind::RootDir => Option::None,
      _ => Option::Some(self.slice_path(0usize, previous_end)),
    }
  }

  /// Returns the final ordinary component, when the path has one.
  public func file_name(self: *Path) -> Option<OsStr> {
    match self.file_name_range() {
      Option::Some(value) => {
        Option::Some((*self).os.slice_view(value.start, value.end))
      }
      Option::None => Option::None,
    }
  }

  /// Returns the file name without its final extension.
  ///
  /// A name that begins with the only `.` (such as `.profile`) has no
  /// extension, so the whole name is its stem. A trailing `.` gives an empty
  /// extension and a stem without that dot.
  public func file_stem(self: *Path) -> Option<OsStr> {
    let name = match self.file_name_range() {
      Option::Some(value) => value,
      Option::None => { return Option::None; },
    };
    let bytes = path_bytes(self);
    match last_dot(bytes, name.start, name.end) {
      Option::Some(index) => {
        if index == name.start {
          Option::Some((*self).os.slice_view(name.start, name.end))
        } else {
          Option::Some((*self).os.slice_view(name.start, index))
        }
      }
      Option::None => Option::Some((*self).os.slice_view(name.start, name.end)),
    }
  }

  /// Returns the final extension, excluding the `.`.
  ///
  /// A name that begins with its only `.` has no extension. A trailing `.`
  /// gives an empty extension.
  public func extension(self: *Path) -> Option<OsStr> {
    let name = match self.file_name_range() {
      Option::Some(value) => value,
      Option::None => { return Option::None; },
    };
    let bytes = path_bytes(self);
    match last_dot(bytes, name.start, name.end) {
      Option::Some(index) => {
        if index == name.start {
          Option::None
        } else {
          Option::Some((*self).os.slice_view(index + 1usize, name.end))
        }
      }
      Option::None => Option::None,
    }
  }

  /// Returns the path bytes as UTF-8 text, or `Option::None` when they are not
  /// valid UTF-8.
  public func to_str(self: *Path) -> Option<*str> {
    match (*self).os.to_str() {
      Result::Ok(text) => Option::Some(text),
      Result::Err(_) => Option::None,
    }
  }

  /// Converts the path to text, replacing invalid sequences with U+FFFD.
  public func to_string_lossy(self: *Path) -> Result<String, TryReserveError> {
    (*self).os.to_string_lossy()
  }

  /// Converts the path to text through `allocator`, replacing invalid
  /// sequences with U+FFFD.
  public func to_string_lossy_in<A: Allocator>(
    self: *Path,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    (*self).os.to_string_lossy_in(allocator)
  }

  /// Copies the path into a new global `OsString`.
  public func to_os_string(self: *Path) -> Result<OsString, TryReserveError> {
    (*self).os.to_os_string()
  }

  /// Copies the path into a new owned `PathBuf`.
  public func to_path_buf(self: *Path) -> Result<PathBuf, TryReserveError> {
    match self.to_os_string() {
      Result::Ok(os) => Result::Ok(PathBuf { os: os }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Joins `child` lexically and returns a new `PathBuf`.
  ///
  /// An absolute child replaces the whole path. On Windows a root-relative
  /// child keeps the source prefix. Otherwise the child is appended with one
  /// separator when needed.
  public func join(self: *Path, child: *Path) -> Result<PathBuf, TryReserveError> {
    join_bytes(path_bytes(self), path_bytes(child))
  }

  /// Joins a string child lexically.
  public func join_str(self: *Path, child: *str) -> Result<PathBuf, TryReserveError> {
    let child_path = Path::new(child);
    self.join(&child_path)
  }

  /// Joins an OS-string child lexically.
  public func join_os(self: *Path, child: *OsStr) -> Result<PathBuf, TryReserveError> {
    let child_path = Path::from_os_str(child);
    self.join(&child_path)
  }

  /// Reports whether `base` is a component-wise prefix of this path.
  ///
  /// Comparison is lexical, so `/foo` is not a prefix of `/foobar`. An empty
  /// base is a prefix of every path.
  public func starts_with(self: *Path, base: *Path) -> bool {
    let mut left = self.components();
    let mut right = base.components();
    while right.has_next() {
      let wanted = right.next();
      if !left.has_next() {
        return false;
      }
      let found = left.next();
      if !same_component(found, wanted) {
        return false;
      }
    }
    true
  }

  /// Reports whether `suffix` is a component-wise suffix of this path.
  ///
  /// An empty suffix matches every path. The suffix boundary must be a
  /// component boundary, so `foo` is not a suffix of `barfoo`.
  public func ends_with(self: *Path, suffix: *Path) -> bool {
    let mut suffix_count = 0usize;
    let mut suffix_iter = suffix.components();
    while suffix_iter.has_next() {
      let _ = suffix_iter.next();
      suffix_count += 1;
    }
    let mut total = 0usize;
    let mut all = self.components();
    while all.has_next() {
      let _ = all.next();
      total += 1;
    }
    if suffix_count > total {
      return false;
    }
    let mut skip = total - suffix_count;
    let mut left = self.components();
    while skip > 0 {
      let _ = left.next();
      skip -= 1;
    }
    let mut right = suffix.components();
    while right.has_next() {
      if !left.has_next() {
        return false;
      }
      if !same_component(left.next(), right.next()) {
        return false;
      }
    }
    true
  }

  /// Removes a component-wise prefix and returns the remaining tail.
  ///
  /// Returns `Option::None` when `base` is not a prefix. Stripping the whole
  /// path returns the empty path.
  public func strip_prefix(self: *Path, base: *Path) -> Option<Path> {
    if !self.starts_with(base) {
      return Option::None;
    }
    let bytes = path_bytes(self);
    let mut base_iter = base.components();
    let mut left = self.components();
    while base_iter.has_next() {
      let _ = base_iter.next();
      let _ = left.next();
    }
    if !left.has_next() {
      return Option::Some(self.slice_path(0usize, 0usize));
    }
    let next = left.next();
    let start = next.start;
    Option::Some(self.slice_path(start, bytes.len()))
  }

  /// Reports whether the path is an ancestor of `other` or equal to it.
  public func is_ancestor_of(self: *Path, other: *Path) -> bool {
    other.starts_with(self)
  }
}

func last_dot(bytes: *[u8], start: usize, end: usize) -> Option<usize> {
  let mut index = end;
  while index > start {
    index -= 1;
    if bytes[index] == 46u8 {
      return Option::Some(index);
    }
  }
  Option::None
}

impl PartialEq for Path {
  /// Compares paths component by component.
  func eq(self: *Path, other: *Path) -> bool {
    let mut left = self.components();
    let mut right = other.components();
    while left.has_next() {
      if !right.has_next() {
        return false;
      }
      if !same_component(left.next(), right.next()) {
        return false;
      }
    }
    !right.has_next()
  }
}

impl Eq for Path {}

func path_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

func write_path_text(
  bytes: *[u8],
  f: *mut Formatter,
  developer: bool,
) -> Result<(), FmtError> {
  let os = os_str_from_valid_bytes(bytes);
  match os.to_string_lossy() {
    Result::Ok(text) => {
      let view = text.as_str();
      if developer {
        f.debug_text(view)
      } else {
        f.text(view)
      }
    }
    Result::Err(_) => Result::Err(FmtError::WriteFailed),
  }
}

impl Format<Human> for Path {
  func fmt(self: *Path, f: *mut Formatter) -> Result<(), FmtError> {
    write_path_text(path_bytes(self), f, false)
  }

  func supports(self: *Path, spec: Spec) -> bool {
    path_supports(spec)
  }

  func kind(self: *Path) -> ValueKind {
    ValueKind::Text
  }
}

impl Format<Developer> for Path {
  func fmt(self: *Path, f: *mut Formatter) -> Result<(), FmtError> {
    write_path_text(path_bytes(self), f, true)
  }

  func supports(self: *Path, spec: Spec) -> bool {
    path_supports(spec)
  }

  func kind(self: *Path) -> ValueKind {
    ValueKind::Text
  }
}

impl AsRef<OsStr> for Path {
  /// Returns the underlying OS string view of the path.
  func as_ref(self: *Path) -> *OsStr {
    &(*self).os
  }
}

impl From<OsStr> for Path {
  /// Wraps an OS string view without copying its bytes.
  func from(value: OsStr) -> Path {
    Path { os: value }
  }
}

impl From<*str> for Path {
  /// Creates a path view of a Seal string without copying.
  func from(value: *str) -> Path {
    Path::new(value)
  }
}
