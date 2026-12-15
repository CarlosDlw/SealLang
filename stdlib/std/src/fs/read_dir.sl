//! Directory iteration.

module fs;

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use ffi::OsStr;
use ffi::OsString;
use ffi::OsStringError;
use path::Path;
use path::PathBuf;
use sys::DirStep;
use sys::read_dir_close as runtime_read_dir_close;
use sys::read_dir_next as runtime_read_dir_next;
use sys::read_dir_open as runtime_read_dir_open;
use vec::TryReserveError;
use vec::Vec;

/// One entry yielded by `ReadDir`.
public struct DirEntry {
  parent: PathBuf,
  name: OsString,
  kind: FileType,
}

impl DirEntry {
  /// Returns the entry name without its parent directory.
  public func file_name(self: *DirEntry) -> OsStr {
    (*self).name.as_os_str()
  }

  /// Returns the entry name as an owned OS string.
  public func os_name(self: *DirEntry) -> Result<OsString, TryReserveError> {
    let name = (*self).name.as_os_str();
    name.to_os_string()
  }

  /// Returns the full path of the entry.
  ///
  /// The returned path is built from the parent directory passed to
  /// `read_dir` and the entry name. It does not touch the filesystem.
  public func path(self: *DirEntry) -> Result<PathBuf, TryReserveError> {
    let mut result = self.parent_copy()?;
    let name = (*self).name.as_os_str();
    result.push_os(&name)?;
    Result::Ok(result)
  }

  /// Returns the file kind stored by the directory iterator.
  ///
  /// When the platform reported `Unknown`, this method queries the entry with
  /// `symlink_metadata`.
  public func file_type(self: *DirEntry) -> Result<FileType, Error> {
    let kind = (*self).kind;
    if !kind.is_unknown() {
      return Result::Ok(kind);
    }
    let entry_path = match self.path() {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    let entry_view = entry_path.as_path();
    match symlink_metadata_with_path(&entry_view) {
      Result::Ok(metadata) => Result::Ok(metadata.file_type()),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Returns metadata for the entry without following a symbolic link.
  public func metadata(self: *DirEntry) -> Result<Metadata, Error> {
    let entry_path = match self.path() {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    let entry_view = entry_path.as_path();
    symlink_metadata_with_path(&entry_view)
  }

  func parent_copy(self: *DirEntry) -> Result<PathBuf, TryReserveError> {
    let path = (*self).parent.as_path();
    path.to_path_buf()
  }
}

/// An iterator over the entries of a directory.
///
/// `next` returns `Option::None` after the directory is exhausted or after the
/// first terminal iteration error. Each entry is returned in the order the
/// operating system lists it, excluding `.` and `..`. The iterator closes the
/// directory handle when dropped.
public struct ReadDir {
  iterator: u64,
  open: bool,
  finished: bool,
  parent: PathBuf,
  buffer: Vec<u8>,
}

const INITIAL_DIR_BUFFER: usize = 32;

impl ReadDir {
  internal func start(path: *Path) -> Result<ReadDir, Error> {
    let bytes = match validate_path(path) {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); }
    };
    let parent = match path.to_path_buf() {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    let buffer = match Vec::<u8>::from_elem(0u8, INITIAL_DIR_BUFFER) {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    match runtime_read_dir_open(bytes) {
      Result::Ok(iterator) => Result::Ok(ReadDir {
        iterator: iterator,
        open: true,
        finished: false,
        parent: parent,
        buffer: buffer,
      }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Returns the next directory entry, or `Option::None` at the end.
  public func next(self: *mut ReadDir) -> Option<Result<DirEntry, Error>> {
    if (*self).finished {
      return Option::None;
    }
    while true {
      let iterator = (*self).iterator;
      let capacity = (*self).buffer.len();
      let base = (*self).buffer.as_mut_ptr();
      let target: *mut [u8] = unsafe { raw_view(base.with_len(capacity)) };
      let step = match runtime_read_dir_next(iterator, target) {
        Result::Ok(value) => value,
        Result::Err(error) => {
          (*self).finished = true;
          return Option::Some(Result::Err(error));
        }
      };
      match step {
        DirStep::End => {
          (*self).finished = true;
          return Option::None;
        }
        DirStep::NeedCapacity(required) => {
          if required <= capacity {
            (*self).finished = true;
            return Option::Some(Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "directory entry buffer size did not grow",
            )));
          }
          match (*self).buffer.try_reserve(required - capacity) {
            Result::Ok(_) => {}
            Result::Err(_) => {
              (*self).finished = true;
              return Option::Some(Result::Err(Error::from_kind(
                ErrorKind::OUT_OF_MEMORY,
              )));
            }
          }
          (*self).buffer.resize(required, 0u8);
        }
        DirStep::Entry(length, kind_code) => {
          if length > capacity {
            (*self).finished = true;
            return Option::Some(Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "directory entry exceeds its buffer",
            )));
          }
          let data = (*self).buffer.as_slice();
          let bytes = &data[0..length];
          let name = match OsString::from_bytes(bytes) {
            Result::Ok(value) => value,
            Result::Err(error) => {
              let kind = match error {
                OsStringError::InvalidEncoding => ErrorKind::INVALID_DATA,
                OsStringError::Allocation(_) => ErrorKind::OUT_OF_MEMORY,
              };
              return Option::Some(Result::Err(Error::from_kind(kind)));
            }
          };
          let parent = match (*self).parent.as_path().to_path_buf() {
            Result::Ok(value) => value,
            Result::Err(_) => {
              return Option::Some(Result::Err(Error::from_kind(
                ErrorKind::OUT_OF_MEMORY,
              )));
            }
          };
          let entry = DirEntry {
            parent: parent,
            name: name,
            kind: FileType::from_code(kind_code),
          };
          return Option::Some(Result::Ok(entry));
        }
      }
    }
    Option::None
  }

  /// Closes the directory handle early.
  ///
  /// Later calls to `next` return `Option::None`. Dropping an open or already
  /// closed iterator is safe because the handle is released exactly once.
  public func close(self: *mut ReadDir) {
    if (*self).open {
      (*self).open = false;
      (*self).finished = true;
      let iterator = (*self).iterator;
      match runtime_read_dir_close(iterator) {
        Result::Ok(_) => {}
        Result::Err(_) => {}
      }
    }
  }
}

impl Drop for ReadDir {
  func drop(self: *mut ReadDir) {
    self.close();
  }
}
