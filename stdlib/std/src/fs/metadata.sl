//! File metadata, file types, and permission flags.

module fs;

use core::cmp::Eq;
use core::cmp::PartialEq;
use core::option::Option;
use core::time::Timestamp;
use sys::FileStat;
use sys::TYPE_DIRECTORY;
use sys::TYPE_FILE;
use sys::TYPE_OTHER;
use sys::TYPE_SYMLINK;

/// The kind of filesystem object named by a path or directory entry.
public enum FileType {
  /// A regular file.
  File,
  /// A directory.
  Directory,
  /// A symbolic link.
  Symlink,
  /// A device, socket, FIFO, or another non-regular object.
  Other,
  /// The platform could not determine the kind from directory data alone.
  Unknown,
}

impl Copy for FileType {}

impl PartialEq for FileType {
  func eq(self: *FileType, other: *FileType) -> bool {
    match *self {
      FileType::File => match *other {
        FileType::File => true,
        _ => false,
      },
      FileType::Directory => match *other {
        FileType::Directory => true,
        _ => false,
      },
      FileType::Symlink => match *other {
        FileType::Symlink => true,
        _ => false,
      },
      FileType::Other => match *other {
        FileType::Other => true,
        _ => false,
      },
      FileType::Unknown => match *other {
        FileType::Unknown => true,
        _ => false,
      },
    }
  }
}

impl Eq for FileType {}

impl FileType {
  /// Reports whether this is a regular file.
  public func is_file(self: *FileType) -> bool {
    match *self {
      FileType::File => true,
      _ => false,
    }
  }

  /// Reports whether this is a directory.
  public func is_dir(self: *FileType) -> bool {
    match *self {
      FileType::Directory => true,
      _ => false,
    }
  }

  /// Reports whether this is a directory.
  public func is_directory(self: *FileType) -> bool {
    self.is_dir()
  }

  /// Reports whether this is a symbolic link.
  public func is_symlink(self: *FileType) -> bool {
    match *self {
      FileType::Symlink => true,
      _ => false,
    }
  }

  /// Reports whether this is a non-regular object such as a device or socket.
  public func is_other(self: *FileType) -> bool {
    match *self {
      FileType::Other => true,
      _ => false,
    }
  }

  /// Reports whether the kind could not be determined.
  public func is_unknown(self: *FileType) -> bool {
    match *self {
      FileType::Unknown => true,
      _ => false,
    }
  }

  internal func from_code(code: i32) -> FileType {
    if code == TYPE_FILE {
      FileType::File
    } else if code == TYPE_DIRECTORY {
      FileType::Directory
    } else if code == TYPE_SYMLINK {
      FileType::Symlink
    } else if code == TYPE_OTHER {
      FileType::Other
    } else {
      FileType::Unknown
    }
  }
}

/// The permission flags exposed by the portable filesystem API.
///
/// The portable surface tracks the read-only flag. On Unix, `std::os` exposes
/// the complete mode word; `fs::set_permissions` applies the portable flag and
/// updates the write bits on Unix.
public struct Permissions {
  readonly: bool,
}

impl Copy for Permissions {}

impl Permissions {
  /// Reports whether the object is marked read-only.
  public func readonly(self: *Permissions) -> bool {
    (*self).readonly
  }

  /// Changes whether the object is marked read-only.
  public func set_readonly(self: *mut Permissions, readonly: bool) {
    (*self).readonly = readonly;
  }
}

/// Metadata for a filesystem object.
///
/// `metadata` follows symbolic links; `symlink_metadata` describes the link
/// itself. The value is `Copy` and owns no allocation.
public struct Metadata {
  internal size: u64,
  internal modified_seconds: i64,
  internal modified_nanos: u32,
  internal mode: u32,
  internal kind: FileType,
  internal readonly: bool,
  internal has_modified: bool,
}

impl Copy for Metadata {}

impl Metadata {
  /// Returns the byte size of the object.
  public func len(self: *Metadata) -> u64 {
    (*self).size
  }

  /// Reports whether the object has zero bytes.
  public func is_empty(self: *Metadata) -> bool {
    (*self).size == 0
  }

  /// Returns whether the object is a regular file.
  public func is_file(self: *Metadata) -> bool {
    (*self).kind.is_file()
  }

  /// Returns whether the object is a directory.
  public func is_dir(self: *Metadata) -> bool {
    (*self).kind.is_dir()
  }

  /// Returns whether the object is a symbolic link.
  public func is_symlink(self: *Metadata) -> bool {
    (*self).kind.is_symlink()
  }

  /// Returns the kind of the object.
  public func file_type(self: *Metadata) -> FileType {
    (*self).kind
  }

  /// Returns the portable permission flags.
  public func permissions(self: *Metadata) -> Permissions {
    Permissions { readonly: (*self).readonly }
  }

  /// Returns the last modification time in UTC.
  ///
  /// Returns `Option::None` when the platform supplied no timestamp or when
  /// the timestamp predates the Unix epoch.
  public func modified(self: *Metadata) -> Option<Timestamp> {
    if !(*self).has_modified || (*self).modified_seconds < 0 {
      return Option::None;
    }
    Timestamp::from_unix((*self).modified_seconds as u64, (*self).modified_nanos)
  }

  internal func raw_mode(self: *Metadata) -> u32 {
    (*self).mode
  }
}

/// Builds a public metadata value from the runtime record.
internal func metadata_from_stat(stat: FileStat) -> Metadata {
  let kind = FileType::from_code(stat.kind);
  let has_modified = stat.has_modified != 0 && stat.modified_seconds >= 0;
  Metadata {
    size: stat.size,
    modified_seconds: stat.modified_seconds,
    modified_nanos: stat.modified_nanos,
    mode: stat.mode,
    kind: kind,
    readonly: stat.readonly != 0,
    has_modified: has_modified,
  }
}
