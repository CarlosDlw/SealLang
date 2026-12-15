# os

`std::os` exposes the operating-system filesystem details that do not fit the
portable `std::fs` surface. The target selects one set of declarations with
`@cfg`:

- On Unix: `RawFd`, raw descriptor access on `File`, raw `st_mode` on
  `Metadata`, and `chmod`.
- On Windows: `RawHandle` and raw handle access on `File`. Windows has no
  `mode()` or `chmod` because it has no POSIX mode word.

Portable code should use [`std::fs`](fs.md) instead. Using raw handles means
the caller owns closing or transferring the resource.

## Unix

```seal
public type RawFd = i32;
```

`File` extensions (`@cfg(target.os != "windows")`):

| Method | Ownership and behavior |
|--------|------------------------|
| `as_raw_fd(self: *File) -> RawFd` | Returns the borrowed descriptor. `File` keeps ownership; do not close it or pass it to another owner while the `File` is alive. A valid Unix descriptor can be `0`. |
| `into_raw_fd(self: File) -> RawFd` | Consumes the `File`, releases ownership, and returns the descriptor. The original `File` is marked closed so its `Drop` does not close the descriptor. The caller must close it or pass it to `File::from_raw_fd`. |
| `unsafe File::from_raw_fd(fd: RawFd) -> File` | Takes ownership of a live descriptor with no other owner. The returned `File` closes it when dropped. A negative descriptor panics with `File::from_raw_fd received a negative descriptor`; valid descriptors include `0`. |

`Metadata` extensions:

| Method | Behavior |
|--------|----------|
| `mode(self: *Metadata) -> u32` | Returns the raw Unix mode word (`st_mode`), including file-type bits. Use masks such as `& 0o170000` and `& 0o777` or `& 0o7777` to inspect it. |

`os::chmod(path: *Path, mode: u32) -> Result<(), Error>`:

- Validates the path like all filesystem calls: an interior zero byte returns
  `ErrorKind::INVALID_INPUT` with `path contains an interior zero byte` and no
  raw OS code.
- Keeps only the low twelve bits (`mode & 0o7777`) before calling `chmod(2)`.
- Returns the usual mapped filesystem errors with raw code, such as
  `NOT_FOUND` for a missing path or `PERMISSION_DENIED` when the caller lacks
  ownership or privilege.
- The caller needs the normal ownership or privilege to change the mode.
- `fs::set_permissions` is the portable wrapper for the read-only flag; use
  `os::chmod` when a specific mode is needed.

### Ownership and double-close rules

`File::from_raw_fd` is unsafe because Seal cannot verify that the descriptor is
live, open for the requested operations, or unowned. Passing the same descriptor
to two `File::from_raw_fd` values, or calling `from_raw_fd` on a descriptor still
owned by another `File`, causes two owners to close the same descriptor (and may
close an unrelated descriptor that reused the number). `as_raw_fd` is for
borrowing only and must not be closed by the caller while the `File` lives.
`into_raw_fd` transfers ownership; after it returns, the original `File` no
longer closes anything.

## Windows

```seal
public type RawHandle = *raw mut c_void;
```

`File` extensions (`@cfg(target.os == "windows")`):

| Method | Ownership and behavior |
|--------|------------------------|
| `as_raw_handle(self: *File) -> RawHandle` | Returns the borrowed `HANDLE`. `File` keeps ownership. |
| `into_raw_handle(self: File) -> RawHandle` | Consumes the `File`, releases ownership, and returns the handle; the original `File` does not close it. |
| `unsafe File::from_raw_handle(handle: RawHandle) -> File` | Takes ownership of a live handle with no other owner. A null handle panics with `File::from_raw_handle received a null handle`. The returned `File` closes the handle when dropped. |

The same ownership rules apply as on Unix: one owner per handle, borrow with
`as_raw_handle`, transfer with `into_raw_handle`, and reclaim only once with
`from_raw_handle`. The Windows runtime branch and this API were not executed on
the Linux verification host; the source compiles the declarations under `@cfg`
and the portable `std::fs` tests exercise the shared handle ownership model.

## Examples

```seal
@cfg(target.os != "windows")
func take_ownership(path: *Path) -> Result<(), Error> {
  let file = match fs::File::open(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let fd = file.into_raw_fd();
  let mut owned = unsafe { fs::File::from_raw_fd(fd) };
  let _ = owned.as_raw_fd();
  match os::chmod(path, 0o600u32) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); }
  }
  Result::Ok(())
}
```

The `drop(owned)` at scope exit closes the descriptor exactly once.

## Tests

[`examples/stdlib/tests/os.sl`](../../../examples/stdlib/tests/os.sl) covers the
Unix host behavior: `as_raw_fd` borrowing, `try_clone` producing a distinct
descriptor, `into_raw_fd` followed by `from_raw_fd` ownership reclaim, `chmod`
mode changes and read-only reporting, missing-path and NUL errors, and cleanup
after dropping reclaimed handles. The Windows raw-handle test is compiled only
under `@cfg(target.os == "windows")` and was not run on this Linux host.
