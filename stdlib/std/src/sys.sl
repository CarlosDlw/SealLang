//! Private operating-system porting boundary for the hosted standard library.
//!
//! Portable modules (`std::path`, `std::fs`) import only this module. All
//! runtime declarations live in `sys/ffi.sl`, all platform-independent status
//! mapping lives here, and path syntax lives in `sys/path.sl`. The module is
//! not part of the public package API; a new target adds an implementation of
//! this surface and a runtime adapter without changing the public modules.
module sys;

use core::io::Error;
use core::io::ErrorKind;
use core::result::Result;

/// The C-layout metadata block exchanged with the runtime.
///
/// The field order and widths must match `SealFsStat` in `seal_rt.h`. The
/// reserved field makes the layout explicit and keeps the C compiler's
/// padding from differing from Seal's.
internal extern struct FileStat {
  internal size: u64,
  internal modified_seconds: i64,
  internal modified_nanos: u32,
  internal mode: u32,
  internal kind: i32,
  internal readonly: i32,
  internal has_modified: i32,
  internal reserved: i32,
}

/// Open-option bits shared with `seal_rt.h`.
internal const OPEN_READ: u32 = 1;
internal const OPEN_WRITE: u32 = 2;
internal const OPEN_APPEND: u32 = 4;
internal const OPEN_TRUNCATE: u32 = 8;
internal const OPEN_CREATE: u32 = 16;
internal const OPEN_CREATE_NEW: u32 = 32;

/// Seek origins shared with `seal_rt.h`.
internal const SEEK_START: i32 = 0;
internal const SEEK_CURRENT: i32 = 1;
internal const SEEK_END: i32 = 2;

/// File-kind tags shared with `seal_rt.h`.
internal const TYPE_UNKNOWN: i32 = 0;
internal const TYPE_FILE: i32 = 1;
internal const TYPE_DIRECTORY: i32 = 2;
internal const TYPE_SYMLINK: i32 = 3;
internal const TYPE_OTHER: i32 = 4;

/// Maps a runtime status code to the public opaque error kind.
internal func error_from_status(status: i32, raw_error: i32) -> Error {
  let kind = match status {
    1 => ErrorKind::NOT_FOUND,
    2 => ErrorKind::PERMISSION_DENIED,
    3 => ErrorKind::ALREADY_EXISTS,
    4 => ErrorKind::INVALID_INPUT,
    5 => ErrorKind::INVALID_DATA,
    6 => ErrorKind::INTERRUPTED,
    7 => ErrorKind::UNEXPECTED_EOF,
    8 => ErrorKind::WOULD_BLOCK,
    9 => ErrorKind::WRITE_ZERO,
    10 => ErrorKind::DIRECTORY_NOT_EMPTY,
    11 => ErrorKind::IS_DIRECTORY,
    12 => ErrorKind::NOT_DIRECTORY,
    13 => ErrorKind::CROSSES_DEVICES,
    14 => ErrorKind::READ_ONLY,
    15 => ErrorKind::STORAGE_FULL,
    16 => ErrorKind::FILE_TOO_LARGE,
    17 => ErrorKind::UNSUPPORTED,
    18 => ErrorKind::OTHER,
    19 => ErrorKind::OUT_OF_MEMORY,
    _ => ErrorKind::OTHER,
  };
  if raw_error != 0 {
    Error::from_raw(kind, raw_error)
  } else {
    Error::from_kind(kind)
  }
}

/// Converts a status-only runtime result to `Result<(), Error>`.
internal func result_unit(status: i32, raw_error: i32) -> Result<(), Error> {
  if status == 0 {
    Result::Ok(())
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

/// Returns whether `path` contains a zero byte.
internal func contains_nul(path: *[u8]) -> bool {
  let mut index = 0usize;
  while index < path.len() {
    if path[index] == 0u8 {
      return true;
    }
    index += 1;
  }
  false
}
