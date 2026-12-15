# fs

`std::fs` is the hosted filesystem surface. It owns file handles, exposes file
metadata, permissions, directory iteration, links, and recursive removal, and
reports failures as [`io::Error`](io.md) with a stable `ErrorKind` and the raw
operating-system code when one exists.

Operations are thin wrappers over the private runtime ABI (`seal_fs_v1_*`).
Portable code never imports the system layer or declares libc functions.

## Path validation and errors

Every filesystem function validates its path before a system call:

- A path containing a zero byte returns `ErrorKind::INVALID_INPUT` with the
  message `path contains an interior zero byte` and no raw OS code.
- Allocation failures inside the stdlib return `ErrorKind::OUT_OF_MEMORY` and
  no raw OS code.
- Operating-system failures preserve the raw platform code in
  `raw_os_error()` and map to a stable category. Unknown codes become `OTHER`.

Unix error mapping:

| Platform condition | `ErrorKind` |
|--------------------|-------------|
| `ENOENT` | `NOT_FOUND` |
| `ENOTDIR` | `NOT_DIRECTORY` |
| `EACCES`, `EPERM` | `PERMISSION_DENIED` |
| `EEXIST` | `ALREADY_EXISTS` |
| `EINVAL`, `ENAMETOOLONG`, `ELOOP` | `INVALID_INPUT` |
| `EINTR` | `INTERRUPTED` |
| `EAGAIN`, `EWOULDBLOCK` | `WOULD_BLOCK` |
| `ENOTEMPTY` | `DIRECTORY_NOT_EMPTY` |
| `EISDIR` | `IS_DIRECTORY` |
| `EXDEV` | `CROSSES_DEVICES` |
| `EROFS` | `READ_ONLY` |
| `ENOSPC`, `EDQUOT` | `STORAGE_FULL` |
| `EFBIG` | `FILE_TOO_LARGE` |
| `ENOSYS`, `EOPNOTSUPP`, `ENOTSUP` | `UNSUPPORTED` |
| anything else | `OTHER` |

Windows error mapping uses the matching `ERROR_*` families: file/path not found
and invalid drive become `NOT_FOUND`; access denied and privilege not held
become `PERMISSION_DENIED`; already exists/file exists become
`ALREADY_EXISTS`; invalid name/parameter/data, bad pathname, and filename range
become `INVALID_INPUT`; sharing/lock violations become `WOULD_BLOCK`;
directory not empty, directory (not a directory), write protect, disk full,
not same device, file too large, operation aborted, broken pipe/handle EOF, and
not supported map to their corresponding categories; other codes become
`OTHER`.

The runtime reports allocation failures as `OTHER` with `ENOMEM` or
`ERROR_OUTOFMEMORY`; stdlib allocation failures return `OUT_OF_MEMORY` without
a raw code.

## `OpenOptions`

`OpenOptions` is `Copy` and uses consuming builder methods:

```seal
OpenOptions::new()
  .read(true)
  .write(true)
  .create(true)
  .truncate(true)
  .open(path)
```

| Method | Effect |
|--------|--------|
| `new()` | All flags false; opening fails with `INVALID_INPUT`. |
| `read(value)` | Read access. |
| `write(value)` | Write access. |
| `append(value)` | Grants write access and moves every write to the end of the file. |
| `truncate(value)` | Truncates an existing file when opened. |
| `create(value)` | Creates the file when missing. |
| `create_new(value)` | Creates a new file that must not exist; takes precedence over `create` and `truncate`. |

`open` rejects a configuration with no `read`, `write`, or `append` access,
and rejects `create`, `create_new`, or `truncate` without `write` or `append`,
with `INVALID_INPUT` and a descriptive message. `create_new` uses exclusive
creation (`O_CREAT | O_EXCL` on Unix, `CREATE_NEW` on Windows). `append` uses
`O_APPEND` on Unix and `FILE_APPEND_DATA` on Windows. On Windows, `create`
combined with `truncate` uses `CREATE_ALWAYS`; `create` alone uses
`OPEN_ALWAYS`; `truncate` alone uses `TRUNCATE_EXISTING`.

## `File`

`File` owns an operating-system descriptor or handle. On Unix a valid handle
may be descriptor `0`, so ownership is tracked separately from the handle
value. `File` is closed exactly once by `Drop`; a file opened and moved into
`into_raw_fd`/`into_raw_handle` is not closed by its original `File`.

| API | Behavior |
|-----|----------|
| `File::open(path)` | Opens an existing file for reading (`OpenOptions::new().read(true)`). |
| `File::create(path)` | Creates or truncates a file for writing. |
| `read_bytes(buffer)` | Reads up to `buffer.len()` bytes and returns the count; `Ok(0)` means EOF for a non-empty request. |
| `write_bytes(bytes)` | Writes up to `bytes.len()` bytes and returns the count accepted. |
| `write_all_bytes(bytes)` | Retries short writes and `INTERRUPTED`; a zero-byte write returns `WRITE_ZERO` with `file write made no progress`; a count larger than requested returns `INVALID_DATA`. |
| `seek_to(position: SeekFrom)` | Moves the cursor and returns the absolute position. A `Start` value above `i64::MAX` returns `INVALID_INPUT` with `seek position exceeds the platform offset range`. |
| `sync_all()` | Flushes file data and metadata to storage. |
| `sync_data()` | Flushes file data to storage. |
| `set_len(length)` | Truncates or extends the file to `length` bytes. |
| `metadata()` | Returns metadata for the open file. |
| `try_clone()` | Duplicates the descriptor/handle into a new independent `File`; either can be dropped without closing the other. |

`File` implements:

- `Read` via `read_bytes`,
- `Seek` via `seek_to`,
- `Write` (the formatting-compatible legacy trait) via `write_bytes` mapping
  `io::Error` into `WriteError` through `Error::write_error`; its `flush`
  implementation calls `sync_data` and maps failures the same way.

`File` is not `Clone` and has no `Copy`; use `try_clone` for an owned duplicate.

## Metadata, file types, and permissions

`FileType` is a `Copy`, `PartialEq`, `Eq` enum with `File` (regular file),
`Directory`, `Symlink`, `Other` (device, socket, FIFO, or another non-regular
object), and `Unknown` (the platform could not determine the kind from
directory data). Methods: `is_file()`, `is_dir()`, `is_directory()` (alias),
`is_symlink()`, `is_other()`, and `is_unknown()`.

`Permissions` is `Copy` and holds the portable read-only flag:
`readonly()` and `set_readonly(bool)`.

`Metadata` is `Copy` and exposes:

- `len()`, `is_empty()`, `is_file()`, `is_dir()`, `is_symlink()`,
  `file_type()`, `permissions()`,
- `modified()` returning `Option<Timestamp>` in UTC; it returns
  `Option::None` when the platform supplied no timestamp or when the time
  predates the Unix epoch. Windows `FILETIME` values are converted to Unix
  time including subsecond nanoseconds.

`fs::set_permissions(path, permissions)` applies only the read-only flag. On
Unix, `readonly = true` clears all write bits (`~0222`), and `readonly = false`
sets the owner write bit (`0200`); on Windows it maps to the read-only file
attribute. Unix metadata reports `readonly` as true when no write bit remains,
so a mode such as `0400` is read-only and `0600` is not. The raw Unix mode word
is available through [`std::os::Metadata::mode`](os.md).

## Directory iteration

`fs::read_dir(path)` returns a `ReadDir` iterator. `ReadDir::next()` yields
`Option<Result<DirEntry, Error>>` in the order the operating system lists
entries, skipping `.` and `..`. The initial internal name buffer is 32 bytes;
an entry that does not fit reports the required capacity, the iterator grows
and retries the same entry, so names are never truncated and later entries are
never skipped. A terminal iteration error is returned once and later calls
return `None`. `close()` releases the directory handle early and makes later
`next()` calls return `None`; `Drop` calls `close()`, so dropping an open or
already closed iterator is safe and releases the handle exactly once.

`DirEntry`:

| Method | Result |
|--------|--------|
| `file_name()` | Borrowed `OsStr` name without the parent directory. |
| `os_name()` | Owned `OsString` copy; returns `TryReserveError`. |
| `path()` | Full path built lexically from the parent passed to `read_dir` and the entry name; returns `TryReserveError`; does not touch the filesystem. |
| `file_type()` | File kind recorded by the iterator. When the platform reported `Unknown`, it queries `symlink_metadata` and maps allocation failure to `OUT_OF_MEMORY`. |
| `metadata()` | Metadata without following a final symbolic link (`symlink_metadata` behavior). |

## Free functions

| Function | Behavior |
|----------|----------|
| `open(path)` | Equivalent to `File::open`. |
| `create(path)` | Equivalent to `File::create`. |
| `read(path)` | Opens for reading and returns all bytes in a new `Vec<u8>`. The handle is closed before returning an error; kind and raw code are preserved. |
| `read_to_string(path)` | Opens for reading and returns all bytes as UTF-8 text. Invalid UTF-8 returns `INVALID_DATA` with `stream did not contain valid UTF-8`; the handle is closed before returning an error. |
| `write(path, contents)` | Creates or truncates `path` and writes every byte of `contents`. |
| `metadata(path)` | Metadata following a final symbolic link. |
| `symlink_metadata(path)` | Metadata without following a final symbolic link. |
| `read_dir(path)` | Directory iterator (see above). |
| `create_dir(path)` | Creates one directory; the parent must exist. Existing path returns `ALREADY_EXISTS`. |
| `create_dir_all(path)` | Creates the directory and every missing parent. An existing directory is success; an empty path is success; if a component exists as a non-directory, the creation error is returned. |
| `remove_file(path)` | Removes a file or symbolic link. Removing a symbolic link removes the link, not its target. |
| `remove_dir(path)` | Removes an empty directory. A non-empty directory returns `DIRECTORY_NOT_EMPTY`; a non-directory returns `NOT_DIRECTORY`. |
| `remove_dir_all(path)` | Recursively removes a directory tree without following symbolic links (see below). |
| `rename(old, new)` | Renames a file or directory; replacement follows the platform's rename semantics and is exposed through `ErrorKind`. |
| `copy(source, destination)` | Copies file contents and returns the copied byte count. On Unix source permission bits are applied to the destination. On Unix, copying a file onto itself is detected by device and inode and returns `INVALID_INPUT`. Destination errors such as a missing directory or permission failure are reported as usual. |
| `hard_link(original, link)` | Creates a hard link at `link` pointing to `original` (same volume/filesystem). |
| `symlink(original, link)` | Creates a symbolic link at `link` whose stored target is `original`. On Windows the runtime selects a directory link when `original` resolves to a directory and retries without `SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE` on systems that reject it; creating links may require privileges in that environment. |
| `read_link(path)` | Reads the stored target of a symbolic link as a `PathBuf`; relative targets stay relative. The buffer starts at 256 bytes and grows on demand for long targets. On Unix a non-link returns `INVALID_INPUT` (`EINVAL`). |
| `canonicalize(path)` | Requires the path to exist. On Unix all symbolic links are resolved to an absolute canonical path; a symlink loop returns `INVALID_INPUT` (`ELOOP`). On Windows the final path uses the DOS volume-name form. The buffer starts at 256 bytes and grows on demand. |
| `set_permissions(path, permissions)` | Applies the portable read-only flag as described above. |

### Recursive removal and symlink safety

`remove_dir_all` first reads the target's own metadata without following a
final link:

- A symbolic-link target is removed as a link (`remove_file`) and is never
  traversed.
- A directory target is walked recursively. Each entry is checked with the
  entry's kind and `symlink_metadata`; directory entries recurse, and every
  other entry (including links to directories) is unlinked with `remove_file`.
  The directory is removed with `remove_dir` after its entries are gone.
- Any other target returns `NOT_DIRECTORY` with `remove_dir_all target is not
  a directory`.

This means `remove_dir_all` removes a link inside a tree without deleting the
linked target, and calling it on a link to a directory removes only the link.

## Examples

```seal
use std::fs;
use std::io::Error;
use std::io::ErrorKind;
use std::path::Path;

func read_optional(path: *Path) -> Result<Option<String>, Error> {
  match fs::read_to_string(path) {
    Result::Ok(text) => Result::Ok(Option::Some(text)),
    Result::Err(error) => {
      if error.kind() == ErrorKind::NOT_FOUND {
        Result::Ok(Option::None)
      } else {
        Result::Err(error)
      }
    }
  }
}

func write_report(path: *Path) -> Result<(), Error> {
  let directory = path.parent().unwrap();
  match fs::create_dir_all(&directory) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); }
  }
  fs::write(path, "ready".as_bytes())
}
```

## Platform notes and verification

- Linux/macOS/BSD use the Unix branch: raw byte paths, POSIX file descriptors,
  `st_mode` timestamps, and POSIX error codes.
- Windows uses UTF-8/WTF-8 paths converted to extended-length wide paths,
  `HANDLE` values, `FILETIME` conversion, `CopyFileW`/`CreateHardLinkW`/
  `CreateSymbolicLinkW`/`GetFinalPathNameByHandleW`, and Windows error codes.
- The Windows runtime branch and Windows-only raw-handle tests are present in
  source but were not compiled or executed on the Linux verification host. Only
  Unix behavior was exercised natively; see the test logs in the final report
  for the exact commands and limitations.

## Tests

- [`examples/stdlib/tests/fs_file.sl`](../../../examples/stdlib/tests/fs_file.sl):
  NUL and bad-option rejection, file lifecycle, open flag matrix, seeking,
  truncation, syncing, metadata, permissions, cloning, legacy `Write`, missing
  paths, directory-as-file errors, invalid UTF-8, and drop behavior.
- [`examples/stdlib/tests/fs_tree.sl`](../../../examples/stdlib/tests/fs_tree.sl):
  recursive directory creation, long directory-entry names, `.`/`..` skipping,
  `DirEntry` paths and metadata, `ReadDir` close/drop, rename, copy, hard links,
  canonicalize, symlink metadata and `read_link`, long targets/deep paths,
  symlink loops, non-empty removal errors, and symlink-safe `remove_dir_all`.
- [`examples/stdlib/tests/os.sl`](../../../examples/stdlib/tests/os.sl):
  Unix raw descriptors and `chmod`; the Windows raw-handle test is cfg-gated.
