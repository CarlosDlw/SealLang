# path

`std::path` provides lexical filesystem paths over the platform's native
encoding. A path never touches the filesystem: `is_absolute`, `parent`,
`join`, `starts_with`, and the other operations inspect bytes only.

- `Path` is a copied, borrowed view over an `OsStr`. Copying it copies only the
  view descriptor, not the path bytes.
- `PathBuf` is an owned, mutable path backed by `OsString<Global>`.
- `Path::new("alpha/beta")` borrows the string literal. `PathBuf::from_str`,
  `Path::from_path`/`to_path_buf`, and every `join`/`push` copy allocate and
  report `TryReserveError`.

The platform rules come from `std::sys`, selected at compile time by `@cfg`:

- **Unix:** separator `/`, root `/`, no prefixes. A path is absolute when it
  starts with `/`.
- **Windows:** separators `/` and `\`; drive prefixes such as `C:`, UNC prefixes
  such as `\\server\share`, verbatim prefixes such as `\\?\C:\`, and device
  namespaces. `C:foo` has a prefix but no root and is not absolute; `\foo` has a
  root but no prefix; `C:\foo`, UNC share roots, and `\\?\` names can be
  absolute. See the [os](os.md) chapter and the runtime tests for the native
  behavior; Windows-specific paths were not executed on the Linux verification
  host.

## `Path`

| Method | Result |
|--------|--------|
| `Path::new(value: *str)` | Borrowed path from UTF-8 text. |
| `Path::from_os_str(value: *OsStr)` | Borrowed path from an existing OS string view. |
| `as_os_str()` | The underlying `OsStr` view. |
| `len()` / `is_empty()` | Byte length / emptiness. |
| `is_absolute()` | Whether the target considers the path absolute. |
| `has_root()` | Whether the path has a root component. |
| `components()` | A non-allocating `Components` iterator. |
| `parent()` | Path without the final component, or `Option::None` for an empty, rooted, or prefix-only path. A single relative component has the empty path as its parent. |
| `file_name()` | Final ordinary component as an `OsStr`, or `Option::None` when the final component is `.`, `..`, a root, or a prefix. |
| `file_stem()` | File name without the final extension. A name such as `.profile` has no extension, so its stem is the whole name. A trailing `.` gives a stem without the dot and an empty extension. |
| `extension()` | Bytes after the final `.` of the file name; `Option::None` for `.profile` or no dot. A trailing `.` gives `Some("")`. |
| `to_str()` | `Option<*str>`; `None` when the native bytes are not valid UTF-8. |
| `to_string_lossy()` / `to_string_lossy_in<A>(allocator)` | Replaces invalid sequences with U+FFFD; returns `TryReserveError` on allocation failure. |
| `to_os_string()` | Copy into a new `OsString`; returns `TryReserveError`. |
| `to_path_buf()` | Copy into a new `PathBuf`; returns `TryReserveError`. |
| `join(child)` / `join_str(child)` / `join_os(child)` | Lexical join returning `Result<PathBuf, TryReserveError>`. |
| `starts_with(base)` | Component-wise prefix test. |
| `ends_with(suffix)` | Component-wise suffix test. |
| `strip_prefix(base)` | `Option<Path>` with the remaining tail, or `None` when `base` is not a prefix. |
| `is_ancestor_of(other)` | `other.starts_with(self)`, including equality. |

`Path` implements `Copy`, `PartialEq`, `Eq`, `Format<Human>`, and
`Format<Developer>`. Equality compares components, so trailing separators and
repeated separators do not make otherwise equal paths unequal; `.` components
that are skipped also compare equal. Human formatting renders lossy text;
developer formatting renders quoted lossy text. The format implementations
reject the zero, alternate, plus, and space flags and report
`ValueKind::Text`.

### Components

`ComponentKind` is a `Copy`, `PartialEq`, `Eq` enum with variants `Prefix`,
`RootDir`, `CurDir`, `ParentDir`, and `Normal`. `Component` is a `Copy` view
with:

- `as_os_str()` and `as_str()` (`Option<*str>` for UTF-8),
- `kind()`, `is_prefix()`, `is_root_dir()`, `is_cur_dir()`, `is_parent_dir()`,
  and `is_normal()`.

`Components` is a copying, non-allocating iterator over the path bytes. It
normalizes repeated separators, ignores trailing separators, skips `.`
components except for a leading `.` of a relative path (returned as `CurDir`),
and keeps `..` as `ParentDir`. The platform prefix and root are returned as
`Prefix` and `RootDir` components; a root component can carry one separator
byte or be empty for an implicit Windows UNC share root. `next()` panics with
`path components iterator is exhausted` when called after the iterator has no
more components, so callers check `has_next()` first.

`ends_with` and `strip_prefix` are component-wise: `foo` is not a suffix or
prefix of `barfoo`; an empty prefix/suffix matches every path. `strip_prefix`
of the whole path returns the empty path.

### Joining rules

`join` follows `PathBuf::push` lexical rules:

1. An absolute child replaces the base path.
2. On Windows, a root-relative child (for example `\child`) keeps the base
   path's prefix; without a base prefix it replaces the base path.
3. An empty child copies the base; an empty base copies the child.
4. Otherwise one target separator is inserted when the base does not already
   end with one, then the child bytes are appended.

All copying and growth operations check capacity overflow and allocation
failure and return `TryReserveError` without mutating the source path.

## `PathBuf`

| Method | Result |
|--------|--------|
| `PathBuf::new()` | Empty path without allocating. |
| `from_str(value: *str)` | Copies UTF-8 text; returns `TryReserveError`. |
| `from_os_string(value: OsString)` | Takes ownership of an OS string without copying. |
| `from_path(value: *Path)` | Copies a borrowed path; returns `TryReserveError`. |
| `as_path()` | Borrowed `Path` view. |
| `as_os_str()` | Borrowed `OsStr` view. |
| `len()` / `is_empty()` | Byte length / emptiness. |
| `into_os_string()` | Consumes the buffer and returns its `OsString`. |
| `clear()` | Removes every byte while keeping the allocation. |
| `push(child: *Path)` / `push_str(child: *str)` / `push_os(child: *OsStr)` | Appends using the join rules above; returns `TryReserveError` and leaves the value unchanged on failure. |
| `pop()` | Removes the final component and returns `true`; returns `false` when there is no parent (empty, root, or prefix-only). Removing the only relative component leaves the empty path. |
| `PathBuf::try_from(*Path)` / `PathBuf::try_from(*str)` | Trait paths over `from_path` and `from_str`; return `Result<PathBuf, TryReserveError>`. |
| `String::try_from(PathBuf)` | Trait path over `into_os_string().into_string()`; returns `Result<String, OsIntoStringError>`, whose `into_os_string()` recovers the original path bytes. |

The `TryFrom` rows are trait entry points and do not replace `from_str` or
`from_path`, which stay the inherent constructors. `PathBuf` implements
`Format<Human>` and `Format<Developer>` with the same
lossy/quoted behavior and flag restrictions as `Path`. It does not implement
`Clone`, `PartialEq`, or `Eq`; use `as_path()` comparisons or
`PathBuf::from_path` for copies.

## Examples

```seal
use std::path::Path;
use std::path::PathBuf;

func build_path() -> Result<PathBuf, TryReserveError> {
  let base = Path::new("work");
  let mut path = base.join_str("report")?;
  path.push_str("2026.txt")?;
  Result::Ok(path)
}

func names_match() -> bool {
  let path = Path::new("/tmp/archive/notes.txt");
  path.ends_with(Path::new("notes.txt")) &&
    path.file_stem().unwrap().to_str().unwrap() == "notes"
}

func strip_name() -> bool {
  match Path::new("alpha/beta").strip_prefix(Path::new("alpha")) {
    Option::Some(tail) => tail.to_str().unwrap() == "beta",
    Option::None => false,
  }
}
```

## Encoding and errors

`Path` and `PathBuf` store the platform's lossless representation through
`OsStr`/`OsString`: arbitrary non-NUL bytes on Unix, canonical WTF-8 on
Windows. A zero byte is valid in a path value in memory, but all `std::fs`
operations reject it with `ErrorKind::INVALID_INPUT` before making a system
call (see [fs](fs.md)). `Path::to_str()` returns `None` for non-UTF-8 data, and
display conversions use U+FFFD without changing the stored bytes.

Allocation failures in path operations return `TryReserveError`; no path
operation panics. The only panic in the module is calling `Components::next()`
past the end of the iterator.

## Tests

- [`examples/stdlib/tests/path.sl`](../../../examples/stdlib/tests/path.sl):
  empty and rooted paths, component rules, join/prefix/strip, `PathBuf`
  mutations, lossy formatting, and Unix non-UTF-8 round trips.
- [`examples/stdlib/tests/os_string.sl`](../../../examples/stdlib/tests/os_string.sl):
  the underlying OS string encoding and lossy conversions.
