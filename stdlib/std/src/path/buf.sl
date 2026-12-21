//! The owning counterpart of `Path`.

module path;

use core::convert::From;
use core::convert::TryFrom;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Spec;
use core::fmt::ValueKind;
use core::option::Option;
use core::result::Result;
use ffi::OsIntoStringError;
use ffi::OsStr;
use ffi::OsString;
use sys::has_root;
use sys::is_absolute;
use sys::is_separator;
use sys::prefix_len;
use string::String;
use sys::separator_byte;
use vec::TryReserveError;

/// An owned, mutable filesystem path.
///
/// `PathBuf` stores an `OsString` on the global allocator. Methods that grow
/// or copy the path return `TryReserveError` on allocation failure; a failed
/// push leaves the value unchanged.
public struct PathBuf {
  os: OsString,
}

impl PathBuf {
  /// Creates an empty path without allocating.
  public func new() -> PathBuf {
    PathBuf { os: OsString::new() }
  }

  /// Copies a Seal string into a new path.
  public func from_str(value: *str) -> Result<PathBuf, TryReserveError> {
    match OsString::from_str(value) {
      Result::Ok(os) => Result::Ok(PathBuf { os: os }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Creates a path from an owned `OsString` without copying.
  public func from_os_string(value: OsString) -> PathBuf {
    PathBuf { os: value }
  }

  /// Copies a borrowed path.
  public func from_path(value: *Path) -> Result<PathBuf, TryReserveError> {
    value.to_path_buf()
  }

  /// Returns a borrowed `Path` view of the content.
  public func as_path(self: *PathBuf) -> Path {
    let os = (*self).os.as_os_str();
    Path { os: os }
  }

  /// Returns the underlying OS string view.
  public func as_os_str(self: *PathBuf) -> OsStr {
    (*self).os.as_os_str()
  }

  /// Returns the byte length.
  public func len(self: *PathBuf) -> usize {
    (*self).os.len()
  }

  /// Reports whether the path has no bytes.
  public func is_empty(self: *PathBuf) -> bool {
    (*self).os.is_empty()
  }

  /// Consumes the path and returns its `OsString`.
  public func into_os_string(self: PathBuf) -> OsString {
    self.os
  }

  /// Removes every byte while keeping the allocation.
  public func clear(self: *mut PathBuf) {
    (*self).os.clear();
  }

  /// Appends `child` using lexical path rules.
  ///
  /// The value is unchanged when allocation fails or when `child` keeps the
  /// current bytes (the copy of the unchanged value also returns an allocation
  /// failure if it cannot be made).
  public func push(
    self: *mut PathBuf,
    child: *Path,
  ) -> Result<(), TryReserveError> {
    let current = self.as_path();
    let joined = join_bytes(path_bytes(&current), path_bytes(child))?;
    (*self).os = joined.os;
    Result::Ok(())
  }

  /// Appends a string child using lexical path rules.
  public func push_str(
    self: *mut PathBuf,
    child: *str,
  ) -> Result<(), TryReserveError> {
    let child_path = Path::new(child);
    self.push(&child_path)
  }

  /// Appends an OS-string child using lexical path rules.
  public func push_os(
    self: *mut PathBuf,
    child: *OsStr,
  ) -> Result<(), TryReserveError> {
    let child_path = Path::from_os_str(child);
    self.push(&child_path)
  }

  /// Removes the final component.
  ///
  /// Returns `false` and leaves the path unchanged when there is no parent
  /// component to remove (empty, root, or prefix-only paths). Removing the
  /// only relative component leaves the empty path.
  public func pop(self: *mut PathBuf) -> bool {
    let current = self.as_path();
    let parent = match current.parent() {
      Option::Some(value) => value,
      Option::None => { return false; },
    };
    let length = parent.len();
    (*self).os.truncate_valid(length);
    true
  }
}

func largest_usize() -> usize {
  0usize.wrapping_sub(1)
}

func copy_valid_path(bytes: *[u8]) -> Result<PathBuf, TryReserveError> {
  let mut builder = match OsString::try_with_capacity(bytes.len()) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); },
  };
  match builder.append_valid_bytes(bytes) {
    Result::Ok(_) => Result::Ok(PathBuf { os: builder }),
    Result::Err(error) => Result::Err(error),
  }
}

func join_bytes(
  base: *[u8],
  child: *[u8],
) -> Result<PathBuf, TryReserveError> {
  if child.len() > 0 {
    if is_absolute(child) {
      return copy_valid_path(child);
    }
    if has_root(child) {
      let prefix = prefix_len(base);
      if prefix > 0 {
        let maximum = largest_usize();
        if prefix > maximum - child.len() {
          return Result::Err(TryReserveError::CapacityOverflow);
        }
        let mut builder =
          match OsString::try_with_capacity(prefix + child.len()) {
            Result::Ok(value) => value,
            Result::Err(error) => { return Result::Err(error); },
          };
        match builder.append_valid_bytes(&base[0..prefix]) {
          Result::Ok(_) => {}
          Result::Err(error) => { return Result::Err(error); },
        }
        match builder.append_valid_bytes(child) {
          Result::Ok(_) => {}
          Result::Err(error) => { return Result::Err(error); },
        }
        return Result::Ok(PathBuf { os: builder });
      }
      return copy_valid_path(child);
    }
  }
  if child.len() == 0 {
    return copy_valid_path(base);
  }
  if base.len() == 0 {
    return copy_valid_path(child);
  }
  let needs_separator = !is_separator(base[base.len() - 1]);
  let extra = if needs_separator { 1usize } else { 0usize };
  let maximum = largest_usize();
  if base.len() > maximum - extra {
    return Result::Err(TryReserveError::CapacityOverflow);
  }
  let remaining = maximum - extra - base.len();
  if child.len() > remaining {
    return Result::Err(TryReserveError::CapacityOverflow);
  }
  let capacity = base.len() + extra + child.len();
  let mut builder = match OsString::try_with_capacity(capacity) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); },
  };
  match builder.append_valid_bytes(base) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); },
  }
  if needs_separator {
    let separator: [u8; 1] = [separator_byte()];
    match builder.append_valid_bytes(&separator[..]) {
      Result::Ok(_) => {}
      Result::Err(error) => { return Result::Err(error); },
    }
  }
  match builder.append_valid_bytes(child) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); },
  }
  Result::Ok(PathBuf { os: builder })
}

impl Format<Human> for PathBuf {
  func fmt(self: *PathBuf, f: *mut Formatter) -> Result<(), FmtError> {
    let buffer = self.as_path();
    write_path_text(path_bytes(&buffer), f, false)
  }

  func supports(self: *PathBuf, spec: Spec) -> bool {
    path_supports(spec)
  }

  func kind(self: *PathBuf) -> ValueKind {
    ValueKind::Text
  }
}

impl Format<Developer> for PathBuf {
  func fmt(self: *PathBuf, f: *mut Formatter) -> Result<(), FmtError> {
    let buffer = self.as_path();
    write_path_text(path_bytes(&buffer), f, true)
  }

  func supports(self: *PathBuf, spec: Spec) -> bool {
    path_supports(spec)
  }

  func kind(self: *PathBuf) -> ValueKind {
    ValueKind::Text
  }
}

impl From<OsString> for PathBuf {
  /// Creates a path from an owned `OsString` without copying.
  func from(value: OsString) -> PathBuf {
    PathBuf::from_os_string(value)
  }
}

impl From<PathBuf> for OsString {
  /// Consumes the path and returns its owned OS string.
  func from(value: PathBuf) -> OsString {
    value.into_os_string()
  }
}

impl TryFrom<*Path> for PathBuf {
  type Error = TryReserveError;

  /// Copies the path bytes into a new global path buffer.
  func try_from(value: *Path) -> Result<PathBuf, TryReserveError> {
    PathBuf::from_path(value)
  }
}

impl TryFrom<*str> for PathBuf {
  type Error = TryReserveError;

  /// Copies UTF-8 text into a new global path buffer.
  func try_from(value: *str) -> Result<PathBuf, TryReserveError> {
    PathBuf::from_str(value)
  }
}

impl TryFrom<PathBuf> for String {
  type Error = OsIntoStringError;

  /// Validates the path bytes as UTF-8; on failure the error keeps the OS string.
  func try_from(value: PathBuf) -> Result<String, OsIntoStringError> {
    value.into_os_string().into_string()
  }
}
