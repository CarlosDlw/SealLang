//! Platform-specific filesystem extensions.
//!
//! On Unix this module exposes raw file descriptors and the full Unix mode
//! word. On Windows it exposes raw handles. The target selects one set with
//! `@cfg`; portable code uses `std::fs` instead.

module os;

use core::io::Error;
use core::result::Result;
use fs::File;
use fs::Metadata;
use fs::validate_path;
use path::Path;
use sys::chmod as runtime_chmod;

@cfg(target.os != "windows")
public type RawFd = i32;

@cfg(target.os != "windows")
impl File {
  /// Returns the borrowed raw file descriptor.
  ///
  /// The descriptor remains owned by `self`; do not close it directly.
  public func as_raw_fd(self: *File) -> RawFd {
    let value = (*self).raw_value();
    value as i32
  }

  /// Releases ownership and returns the raw file descriptor.
  ///
  /// The caller becomes responsible for closing the descriptor, for example
  /// by passing it to `File::from_raw_fd` or to the operating system.
  public func into_raw_fd(self: File) -> RawFd {
    let mut owned = self;
    let value = owned.take_raw_value();
    value as i32
  }

  /// Takes ownership of an operating-system file descriptor.
  ///
  /// # Safety
  ///
  /// `fd` must be a live file descriptor with no other owner. The returned
  /// `File` closes it when dropped.
  public unsafe func from_raw_fd(fd: RawFd) -> File {
    if fd < 0 {
      panic("File::from_raw_fd received a negative descriptor");
    }
    File::from_raw_value(fd as u64)
  }
}

@cfg(target.os != "windows")
impl Metadata {
  /// Returns the raw Unix mode word (`st_mode`).
  public func mode(self: *Metadata) -> u32 {
    (*self).raw_mode()
  }
}

/// Changes the Unix permission bits of `path`.
///
/// Only the low twelve mode bits are kept, matching `chmod(2)`. The caller
/// needs the usual ownership or privilege to change the mode.
@cfg(target.os != "windows")
public func chmod(path: *Path, mode: u32) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_chmod(bytes, mode)
}

@cfg(target.os == "windows")
public type RawHandle = *raw mut c_void;

@cfg(target.os == "windows")
impl File {
  /// Returns the borrowed raw Windows handle.
  ///
  /// The handle remains owned by `self`; do not close it directly.
  public func as_raw_handle(self: *File) -> RawHandle {
    let value = (*self).raw_value();
    value as *raw mut c_void
  }

  /// Releases ownership and returns the raw Windows handle.
  ///
  /// The caller becomes responsible for closing the handle.
  public func into_raw_handle(self: File) -> RawHandle {
    let mut owned = self;
    let value = owned.take_raw_value();
    value as *raw mut c_void
  }

  /// Takes ownership of an operating-system handle.
  ///
  /// # Safety
  ///
  /// `handle` must be a live handle with no other owner. The returned `File`
  /// closes it when dropped.
  public unsafe func from_raw_handle(handle: RawHandle) -> File {
    if handle.is_null() {
      panic("File::from_raw_handle received a null handle");
    }
    let value = handle as u64;
    File::from_raw_value(value)
  }
}
