//! Free filesystem operations.

module fs;

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use ffi::OsString;
use ffi::OsStringError;
use path::Path;
use path::PathBuf;
use path::path_bytes;
use string::String;
use sys::BufferFill;
use sys::TYPE_DIRECTORY;
use sys::canonicalize as runtime_canonicalize;
use sys::contains_nul;
use sys::copy as runtime_copy;
use sys::hard_link as runtime_hard_link;
use sys::mkdir as runtime_mkdir;
use sys::read_link as runtime_read_link;
use sys::remove_file as runtime_remove_file;
use sys::rename as runtime_rename;
use sys::rmdir as runtime_rmdir;
use sys::set_permissions as runtime_set_permissions;
use sys::stat_path as runtime_stat_path;
use sys::symlink as runtime_symlink;
use vec::Vec;

/// Validates a path for the filesystem boundary and returns its native bytes.
///
/// The returned view borrows `path`; no bytes are copied.
internal func validate_path(path: *Path) -> Result<*[u8], Error> {
  let bytes = path_bytes(path);
  if contains_nul(bytes) {
    return Result::Err(Error::new(
      ErrorKind::INVALID_INPUT,
      "path contains an interior zero byte",
    ));
  }
  Result::Ok(bytes)
}

/// Opens an existing file for reading.
public func open(path: *Path) -> Result<File, Error> {
  File::open(path)
}

/// Creates a file, truncating it when it already exists, and opens it for
/// writing.
public func create(path: *Path) -> Result<File, Error> {
  File::create(path)
}

/// Reads the complete contents of a file into a new byte vector.
public func read(path: *Path) -> Result<Vec<u8>, Error> {
  let mut file = match File::open(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let mut output: Vec<u8> = Vec::new();
  let mut failed = false;
  let mut error_kind = ErrorKind::OTHER;
  let mut error_raw: Option<i32> = Option::None;
  match file.read_to_end(&mut output) {
    Result::Ok(_) => {}
    Result::Err(error) => {
      failed = true;
      error_kind = error.kind();
      error_raw = error.raw_os_error();
    }
  }
  drop(file);
  if failed {
    return Result::Err(match error_raw {
      Option::Some(code) => Error::from_raw(error_kind, code),
      Option::None => Error::from_kind(error_kind),
    });
  }
  Result::Ok(output)
}

/// Reads the complete contents of a file as UTF-8 text.
///
/// Invalid UTF-8 returns `InvalidData`.
public func read_to_string(path: *Path) -> Result<String, Error> {
  let mut file = match File::open(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let mut output = String::new();
  let mut failed = false;
  let mut error_kind = ErrorKind::OTHER;
  let mut error_raw: Option<i32> = Option::None;
  match file.read_to_string(&mut output) {
    Result::Ok(_) => {}
    Result::Err(error) => {
      failed = true;
      error_kind = error.kind();
      error_raw = error.raw_os_error();
    }
  }
  drop(file);
  if failed {
    return Result::Err(match error_raw {
      Option::Some(code) => Error::from_raw(error_kind, code),
      Option::None => Error::from_kind(error_kind),
    });
  }
  Result::Ok(output)
}

/// Creates or truncates a file and writes every byte of `contents` to it.
public func write(path: *Path, contents: *[u8]) -> Result<(), Error> {
  let mut file = match OpenOptions::new()
    .write(true)
    .create(true)
    .truncate(true)
    .open(path)
  {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  file.write_all_bytes(contents)
}

/// Returns metadata for `path`, following a final symbolic link.
public func metadata(path: *Path) -> Result<Metadata, Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  match runtime_stat_path(bytes, true) {
    Result::Ok(stat) => Result::Ok(metadata_from_stat(stat)),
    Result::Err(error) => Result::Err(error),
  }
}

/// Returns metadata for `path` without following a final symbolic link.
public func symlink_metadata(path: *Path) -> Result<Metadata, Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  match runtime_stat_path(bytes, false) {
    Result::Ok(stat) => Result::Ok(metadata_from_stat(stat)),
    Result::Err(error) => Result::Err(error),
  }
}

/// Shared internal helper used by `DirEntry`.
internal func symlink_metadata_with_path(path: *Path) -> Result<Metadata, Error> {
  symlink_metadata(path)
}

/// Returns an iterator over the entries of a directory.
public func read_dir(path: *Path) -> Result<ReadDir, Error> {
  ReadDir::start(path)
}

/// Creates a single directory.
///
/// The parent directory must already exist.
public func create_dir(path: *Path) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_mkdir(bytes)
}

/// Creates a directory and every missing parent directory.
///
/// An already existing directory is success. An empty path is success. If a
/// path component exists as a non-directory, the creation error is returned.
public func create_dir_all(path: *Path) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  if bytes.len() == 0 {
    return Result::Ok(());
  }
  match runtime_mkdir(bytes) {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(error) => {
      if error.kind() == ErrorKind::ALREADY_EXISTS {
        return accept_existing_directory(bytes, error);
      }
      if error.kind() == ErrorKind::NOT_FOUND {
        let parent = match path.parent() {
          Option::Some(value) => value,
          Option::None => { return Result::Err(error); }
        };
        if parent.len() == 0 {
          return Result::Err(error);
        }
        match create_dir_all(&parent) {
          Result::Ok(_) => {}
          Result::Err(parent_error) => { return Result::Err(parent_error); }
        }
        match runtime_mkdir(bytes) {
          Result::Ok(_) => Result::Ok(()),
          Result::Err(retry_error) => {
            if retry_error.kind() == ErrorKind::ALREADY_EXISTS {
              accept_existing_directory(bytes, retry_error)
            } else {
              Result::Err(retry_error)
            }
          }
        }
      } else {
        Result::Err(error)
      }
    }
  }
}

func accept_existing_directory(bytes: *[u8], original: Error) -> Result<(), Error> {
  match runtime_stat_path(bytes, true) {
    Result::Ok(stat) => {
      if stat.kind == TYPE_DIRECTORY {
        Result::Ok(())
      } else {
        Result::Err(original)
      }
    }
    Result::Err(_) => Result::Err(original),
  }
}

/// Removes a file or symbolic link.
public func remove_file(path: *Path) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_remove_file(bytes)
}

/// Removes an empty directory.
public func remove_dir(path: *Path) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_rmdir(bytes)
}

/// Removes a directory tree recursively.
///
/// The target's own metadata is checked first. A symbolic link target is
/// removed as a link and never traversed. Entries inside a directory are
/// checked the same way before recursion, so links inside the tree are
/// unlinked rather than followed. A non-directory, non-symlink target returns
/// `NotDirectory`.
public func remove_dir_all(path: *Path) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let stat = match runtime_stat_path(bytes, false) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  match FileType::from_code(stat.kind) {
    FileType::Symlink => runtime_remove_file(bytes),
    FileType::Directory => remove_directory_tree(path, bytes),
    _ => Result::Err(Error::new(
      ErrorKind::NOT_DIRECTORY,
      "remove_dir_all target is not a directory",
    )),
  }
}

func remove_directory_tree(path: *Path, bytes: *[u8]) -> Result<(), Error> {
  let mut entries = match ReadDir::start(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  while true {
    let next = entries.next();
    let entry = match next {
      Option::Some(result) => {
        match result {
          Result::Ok(value) => value,
          Result::Err(error) => { return Result::Err(error); }
        }
      }
      Option::None => { break; }
    };
    let entry_path = match entry.path() {
      Result::Ok(value) => value,
      Result::Err(_) => {
        return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
      }
    };
    let kind = match entry.file_type() {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); }
    };
    match kind {
      FileType::Directory => {
        let entry_view = entry_path.as_path();
        let entry_bytes = match validate_path(&entry_view) {
          Result::Ok(value) => value,
          Result::Err(error) => { return Result::Err(error); }
        };
        let stat = match runtime_stat_path(entry_bytes, false) {
          Result::Ok(value) => value,
          Result::Err(error) => { return Result::Err(error); }
        };
        match FileType::from_code(stat.kind) {
          FileType::Directory => match remove_directory_tree(&entry_view, entry_bytes) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          },
          _ => match runtime_remove_file(entry_bytes) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          },
        }
      }
      _ => {
        let entry_view = entry_path.as_path();
        match remove_file(&entry_view) {
          Result::Ok(_) => {}
          Result::Err(error) => { return Result::Err(error); }
        }
      }
    }
  }
  entries.close();
  runtime_rmdir(bytes)
}

/// Renames a file or directory.
///
/// Replacing an existing destination follows the target platform's rename
/// semantics, exposed unchanged through `ErrorKind`.
public func rename(old_path: *Path, new_path: *Path) -> Result<(), Error> {
  let old_bytes = match validate_path(old_path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let new_bytes = match validate_path(new_path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_rename(old_bytes, new_bytes)
}

/// Copies a file to a new path and returns the copied byte count.
///
/// The source contents are copied, and on Unix the source permission bits are
/// applied to the destination. Returns `InvalidInput` when source and
/// destination name the same file.
public func copy(source: *Path, destination: *Path) -> Result<u64, Error> {
  let source_bytes = match validate_path(source) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let destination_bytes = match validate_path(destination) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let source_stat = match runtime_stat_path(source_bytes, true) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  match runtime_copy(source_bytes, destination_bytes) {
    Result::Ok(_) => Result::Ok(source_stat.size),
    Result::Err(error) => Result::Err(error),
  }
}

/// Creates a hard link at `link` pointing to `original`.
public func hard_link(original: *Path, link: *Path) -> Result<(), Error> {
  let target_bytes = match validate_path(original) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let link_bytes = match validate_path(link) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_hard_link(target_bytes, link_bytes)
}

/// Creates a symbolic link at `link` whose contents are `original`.
///
/// On Windows the runtime creates a directory link when `original` resolves
/// to a directory and a file link otherwise.
public func symlink(original: *Path, link: *Path) -> Result<(), Error> {
  let target_bytes = match validate_path(original) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let link_bytes = match validate_path(link) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_symlink(target_bytes, link_bytes)
}

/// Reads the target string of a symbolic link as a path.
public func read_link(path: *Path) -> Result<PathBuf, Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let mut buffer = match Vec::<u8>::from_elem(0u8, 256usize) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
    }
  };
  while true {
    let capacity = buffer.len();
    let base = buffer.as_mut_ptr();
    let target: *mut [u8] = unsafe { raw_view(base.with_len(capacity)) };
    let outcome = runtime_read_link(bytes, target);
    match outcome {
      Result::Ok(fill) => match fill {
        BufferFill::Filled(length) => {
          if length > capacity {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "symbolic link target exceeds its buffer",
            ));
          }
          let data = buffer.as_slice();
          let slice = &data[0..length];
          let os = match OsString::from_bytes(slice) {
            Result::Ok(value) => value,
            Result::Err(error) => { return Result::Err(os_string_error(error)); }
          };
          return Result::Ok(PathBuf::from_os_string(os));
        }
        BufferFill::NeedCapacity(required) => {
          if required <= capacity {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "symbolic link buffer size did not grow",
            ));
          }
          match buffer.try_reserve(required - capacity) {
            Result::Ok(_) => {}
            Result::Err(_) => {
              return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
            }
          }
          buffer.resize(required, 0u8);
        }
      },
      Result::Err(error) => {
        if !(error.kind() == ErrorKind::INTERRUPTED) {
          return Result::Err(error);
        }
      }
    }
  }
  Result::Err(Error::new(ErrorKind::OTHER, "unreachable symbolic link loop"))
}

/// Resolves a path to an absolute, canonical path.
///
/// The path must exist. On Unix all symbolic links are resolved; on Windows
/// the runtime returns the final path using the DOS volume-name form.
public func canonicalize(path: *Path) -> Result<PathBuf, Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let mut buffer = match Vec::<u8>::from_elem(0u8, 256usize) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
    }
  };
  while true {
    let capacity = buffer.len();
    let base = buffer.as_mut_ptr();
    let target: *mut [u8] = unsafe { raw_view(base.with_len(capacity)) };
    let outcome = runtime_canonicalize(bytes, target);
    match outcome {
      Result::Ok(fill) => match fill {
        BufferFill::Filled(length) => {
          if length > capacity {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "canonical path exceeds its buffer",
            ));
          }
          let data = buffer.as_slice();
          let slice = &data[0..length];
          let os = match OsString::from_bytes(slice) {
            Result::Ok(value) => value,
            Result::Err(error) => { return Result::Err(os_string_error(error)); }
          };
          return Result::Ok(PathBuf::from_os_string(os));
        }
        BufferFill::NeedCapacity(required) => {
          if required <= capacity {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "canonical path buffer size did not grow",
            ));
          }
          match buffer.try_reserve(required - capacity) {
            Result::Ok(_) => {}
            Result::Err(_) => {
              return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
            }
          }
          buffer.resize(required, 0u8);
        }
      },
      Result::Err(error) => {
        if !(error.kind() == ErrorKind::INTERRUPTED) {
          return Result::Err(error);
        }
      }
    }
  }
  Result::Err(Error::new(ErrorKind::OTHER, "unreachable canonicalize loop"))
}

/// Applies portable permission flags to `path`.
///
/// On Unix `readonly` clears or restores the write bits; on Windows it maps to
/// the read-only file attribute.
public func set_permissions(path: *Path, permissions: Permissions) -> Result<(), Error> {
  let bytes = match validate_path(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  runtime_set_permissions(bytes, permissions.readonly())
}

func os_string_error(error: OsStringError) -> Error {
  let kind = match error {
    OsStringError::InvalidEncoding => ErrorKind::INVALID_DATA,
    OsStringError::Allocation(_) => ErrorKind::OUT_OF_MEMORY,
  };
  Error::from_kind(kind)
}
