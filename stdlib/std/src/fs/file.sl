//! File handles and open options.

module fs;

use core::io::Error;
use core::io::ErrorKind;
use core::io::Write;
use core::io::WriteError;
use core::result::Result;
use io::Read;
use io::Seek;
use io::SeekFrom;
use io::checked_start;
use path::Path;
use sys::OPEN_APPEND;
use sys::OPEN_CREATE;
use sys::OPEN_CREATE_NEW;
use sys::OPEN_READ;
use sys::OPEN_TRUNCATE;
use sys::OPEN_WRITE;
use sys::SEEK_CURRENT;
use sys::SEEK_END;
use sys::SEEK_START;
use sys::close_file as runtime_close_file;
use sys::dup as runtime_dup;
use sys::file_stat as runtime_file_stat;
use sys::open as runtime_open;
use sys::read as runtime_read;
use sys::seek as runtime_seek;
use sys::set_len as runtime_set_len;
use sys::sync as runtime_sync;
use sys::write as runtime_write;

/// Options for opening a file.
///
/// The builder methods consume and return the value, so calls chain:
/// `OpenOptions::new().read(true).write(true).create(true).open(path)`.
public struct OpenOptions {
  read: bool,
  write: bool,
  append: bool,
  truncate: bool,
  create: bool,
  create_new: bool,
}

impl Copy for OpenOptions {}

impl OpenOptions {
  /// Creates options that open an existing file for reading.
  public func new() -> OpenOptions {
    OpenOptions {
      read: false,
      write: false,
      append: false,
      truncate: false,
      create: false,
      create_new: false,
    }
  }

  /// Sets read access.
  public func read(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: value,
      write: self.write,
      append: self.append,
      truncate: self.truncate,
      create: self.create,
      create_new: self.create_new,
    }
  }

  /// Sets write access.
  public func write(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: self.read,
      write: value,
      append: self.append,
      truncate: self.truncate,
      create: self.create,
      create_new: self.create_new,
    }
  }

  /// Sets append mode. Appending grants write access and moves every write to
  /// the end of the file.
  public func append(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: self.read,
      write: self.write,
      append: value,
      truncate: self.truncate,
      create: self.create,
      create_new: self.create_new,
    }
  }

  /// Sets truncation when opening an existing file.
  public func truncate(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: self.read,
      write: self.write,
      append: self.append,
      truncate: value,
      create: self.create,
      create_new: self.create_new,
    }
  }

  /// Sets creation of the file when it does not exist.
  public func create(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: self.read,
      write: self.write,
      append: self.append,
      truncate: self.truncate,
      create: value,
      create_new: self.create_new,
    }
  }

  /// Sets creation of a new file that must not exist. This option takes
  /// precedence over `create` and `truncate`.
  public func create_new(self: OpenOptions, value: bool) -> OpenOptions {
    OpenOptions {
      read: self.read,
      write: self.write,
      append: self.append,
      truncate: self.truncate,
      create: self.create,
      create_new: value,
    }
  }

  /// Opens `path` with these options.
  ///
  /// Returns `InvalidInput` when no access mode is enabled, or when `create`,
  /// `create_new`, or `truncate` is set without write or append access.
  public func open(self: *OpenOptions, path: *Path) -> Result<File, Error> {
    let bytes = match validate_path(path) {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); }
    };
    let read = (*self).read;
    let write = (*self).write;
    let append = (*self).append;
    let has_write = write || append;
    if !read && !has_write {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "open options require read, write, or append",
      ));
    }
    if ((*self).create || (*self).create_new || (*self).truncate) && !has_write {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "create, create_new, and truncate require write or append",
      ));
    }
    let mut flags: u32 = 0;
    if read {
      flags |= OPEN_READ;
    }
    if write {
      flags |= OPEN_WRITE;
    }
    if append {
      flags |= OPEN_APPEND;
    }
    if (*self).truncate {
      flags |= OPEN_TRUNCATE;
    }
    if (*self).create {
      flags |= OPEN_CREATE;
    }
    if (*self).create_new {
      flags |= OPEN_CREATE_NEW;
    }
    match runtime_open(bytes, flags) {
      Result::Ok(handle) => Result::Ok(File { handle: handle, open: true }),
      Result::Err(error) => Result::Err(error),
    }
  }
}

/// An open file handle.
///
/// The handle owns the operating-system file descriptor or handle and closes
/// it when dropped. Handles of value zero are valid on Unix, so ownership is
/// tracked separately from the handle value.
public struct File {
  handle: u64,
  open: bool,
}

impl File {
  /// Opens an existing file for reading.
  public func open(path: *Path) -> Result<File, Error> {
    OpenOptions::new().read(true).open(path)
  }

  /// Creates a file, truncating it when it already exists, and opens it for
  /// writing.
  public func create(path: *Path) -> Result<File, Error> {
    OpenOptions::new().write(true).create(true).truncate(true).open(path)
  }

  /// Reads up to `buffer.len()` bytes and returns how many bytes arrived.
  public func read_bytes(self: *mut File, buffer: *mut [u8]) -> Result<usize, Error> {
    let handle = (*self).handle;
    runtime_read(handle, buffer)
  }

  /// Writes up to `bytes.len()` bytes and returns how many were accepted.
  public func write_bytes(self: *File, bytes: *[u8]) -> Result<usize, Error> {
    let handle = (*self).handle;
    runtime_write(handle, bytes)
  }

  /// Writes every byte, retrying short writes.
  public func write_all_bytes(self: *File, bytes: *[u8]) -> Result<(), Error> {
    let length = bytes.len();
    let mut offset = 0usize;
    while offset < length {
      let remaining = tail_bytes(bytes, offset);
      match (*self).write_bytes(remaining) {
        Result::Ok(count) => {
          let room = length - offset;
          if count == 0 {
            return Result::Err(Error::new(
              ErrorKind::WRITE_ZERO,
              "file write made no progress",
            ));
          }
          if count > room {
            return Result::Err(Error::new(
              ErrorKind::INVALID_DATA,
              "file write returned more bytes than requested",
            ));
          }
          offset += count;
        }
        Result::Err(error) => {
          if !(error.kind() == ErrorKind::INTERRUPTED) {
            return Result::Err(error);
          }
        }
      }
    }
    Result::Ok(())
  }

  /// Moves the file cursor and returns the new absolute position.
  public func seek_to(self: *mut File, position: SeekFrom) -> Result<u64, Error> {
    let handle = (*self).handle;
    match position {
      SeekFrom::Start(value) => {
        let offset = match checked_start(value) {
          Result::Ok(value) => value,
          Result::Err(error) => { return Result::Err(error); }
        };
        runtime_seek(handle, offset, SEEK_START)
      }
      SeekFrom::End(offset) => runtime_seek(handle, offset, SEEK_END),
      SeekFrom::Current(offset) => runtime_seek(handle, offset, SEEK_CURRENT),
    }
  }

  /// Flushes file data and metadata to the underlying storage.
  public func sync_all(self: *File) -> Result<(), Error> {
    let handle = (*self).handle;
    runtime_sync(handle, false)
  }

  /// Flushes file data to the underlying storage.
  public func sync_data(self: *File) -> Result<(), Error> {
    let handle = (*self).handle;
    runtime_sync(handle, true)
  }

  /// Truncates or extends the file to `length` bytes.
  public func set_len(self: *File, length: u64) -> Result<(), Error> {
    let handle = (*self).handle;
    runtime_set_len(handle, length)
  }

  /// Reads metadata for the open file.
  public func metadata(self: *File) -> Result<Metadata, Error> {
    let handle = (*self).handle;
    match runtime_file_stat(handle) {
      Result::Ok(stat) => Result::Ok(metadata_from_stat(stat)),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Duplicates the underlying file handle.
  ///
  /// The returned file owns an independent descriptor or handle and can be
  /// dropped without closing the original file.
  public func try_clone(self: *File) -> Result<File, Error> {
    let handle = (*self).handle;
    match runtime_dup(handle) {
      Result::Ok(copy) => Result::Ok(File { handle: copy, open: true }),
      Result::Err(error) => Result::Err(error),
    }
  }

  internal func from_raw_value(handle: u64) -> File {
    File { handle: handle, open: true }
  }

  internal func raw_value(self: *File) -> u64 {
    (*self).handle
  }

  internal func take_raw_value(self: *mut File) -> u64 {
    let value = (*self).handle;
    (*self).open = false;
    value
  }
}

impl Drop for File {
  func drop(self: *mut File) {
    if (*self).open {
      (*self).open = false;
      let handle = (*self).handle;
      match runtime_close_file(handle) {
        Result::Ok(_) => {}
        Result::Err(_) => {}
      }
    }
  }
}

impl Read for File {
  func read(self: *mut File, buffer: *mut [u8]) -> Result<usize, Error> {
    (*self).read_bytes(buffer)
  }
}

impl Seek for File {
  func seek(self: *mut File, position: SeekFrom) -> Result<u64, Error> {
    (*self).seek_to(position)
  }
}

impl Write for File {
  func write(self: *mut File, bytes: *[u8]) -> Result<usize, WriteError> {
    match (*self).write_bytes(bytes) {
      Result::Ok(count) => Result::Ok(count),
      Result::Err(error) => Result::Err(error.write_error()),
    }
  }

  func flush(self: *mut File) -> Result<(), WriteError> {
    match (*self).sync_data() {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(error) => Result::Err(error.write_error()),
    }
  }
}

func tail_bytes(bytes: *[u8], start: usize) -> *[u8] {
  let raw = bytes as *raw [u8];
  let length = raw.len();
  if start > length {
    panic("file write slice starts past the end of the buffer");
  }
  unsafe { raw_view(raw.data().add(start).with_len(length - start)) }
}
