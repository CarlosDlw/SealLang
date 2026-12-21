# Standard library

The standard library is ordinary Seal source split into two packages:

| Package | Contents | Availability |
|---------|----------|--------------|
| `core` | `default`, `option`, `result`, `str`, `char`, `ptr`, `mem`, `matches`, `from_str`, `cmp`, `hash`, `time`, `numeric`, `convert`, `borrow`, `error`, and the core prelude | dependency-free; no operating system or runtime |
| `std` | a facade over `core`, the hosted prelude, `std::alloc`, `std::boxed`, `std::btreemap`, `std::btreeset`, `std::derive`, `std::env`, `std::ffi`, `std::fs`, `std::hashmap`, `std::hashset`, `std::io`, `std::log`, `std::os`, `std::path`, `std::process`, `std::string`, `std::vec`, and `std::time` | hosted targets |

`core::numeric` gives every numeric primitive the inherent associated constants
`MIN`, `MAX`, and `BITS`, plus the legacy `min_value()` and `max_value()`
associated functions on integers. It also provides the integer Option-returning
`checked_*` methods and the `from_str_radix`, `from_ascii`, and
`from_ascii_radix` parsers. See [`../associated-consts.md`](../associated-consts.md)
for the target-width and float semantics and
[`from_str.md`](from_str.md) for parsing.

A package chooses one mode in its manifest:

```toml
[package]
name = "app"
version = "0.1.0"
stdlib = "std"   # "std" | "core" | "none"
```

`std` injects `core` and `std`, `core` injects only `core`, and `none` injects
neither. Without the field, a hosted target defaults to `std` and a target with
`runtime = "none"` defaults to `core`. See
[`../../project/stdlib.md`](../../project/stdlib.md) for location, digests,
cache, and diagnostics. The `core` and `std` dependency aliases are reserved by
the compiler.

## Chapters

| Chapter | Contents |
|---------|----------|
| [`clone.md`](clone.md) | `core::clone`: the `Clone` contract, the scalar, text, option, result, tuple, and container implementations, what each copy owns, and the difference from `Copy` |
| [`convert.md`](convert.md) | `core::convert`: `From`/`Into`, `TryFrom`/`TryInto`, `Infallible` and conversion errors, `AsRef`/`AsMut`, the reflexive and blanket implementations, the standard library conversions and views, and unsized view arguments |
| [`borrow.md`](borrow.md) | `core::borrow`: the key-preserving `Borrow` contract, its standard library implementations, and the difference from `AsRef` |
| [`error.md`](error.md) | `core::error`: the `Error` trait, its formatting obligations, source chains, and its standard library implementations |
| [`default.md`](default.md) | `Default`, its scalar, container, pointer, and tuple implementations, and the prelude paths |
| [`option.md`](option.md) | `Option<T>`, its queries, transformations, composition, insertion, and extraction |
| [`result.md`](result.md) | `Result<T, E>`, its queries, transformations, composition, extraction, and its `EntryReturn` termination mapping |
| [`propagation.md`](propagation.md) | Postfix `?`, `Try`/`FromResidual`, residual markers, and the `ok_or`/`map_err`/`ok` bridges |
| [`str.md`](str.md) | The borrowed `str` surface: indices, views, iteration, search, splitting, trimming, and UTF-8 |
| [`from_str.md`](from_str.md) | `core::from_str`: the `FromStr` contract, `str::parse`, the accepted text per type, the `ParseError` kinds and byte index, and how a user type opts in |
| [`cmp.md`](cmp.md) | `core::cmp`: `Ordering` and its queries, the `PartialEq`/`Eq` and `PartialOrd`/`Ord` split, the scalar, text, and float implementations, and how generic code states a comparison bound |
| [`derive.md`](derive.md) | `std::derive`: the `Clone`, `Copy`, `Default`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, and `Hash` derive macros, generic bounds, the `@default` helper, unions, and manual-implementation conflicts |
| [`hash.md`](hash.md) | `core::hash`: the `Hash` contract, the `Hasher` sink, the SipHash-1-3 `DefaultHasher` with its reference vectors, the `BuildHasher` factory and `DefaultBuildHasher`, the scalar, text, slice, and `Ordering` implementations, and the rule that equal values hash the same |
| [`btreemap.md`](btreemap.md) | `std::btreemap`: `BTreeMap<K, V, A>` with its ordered entry and node arenas, node bounds, insertion and removal rebalancing, lookup, extremes, iteration, retention, split, and append |
| [`btreeset.md`](btreeset.md) | `std::btreeset`: `BTreeSet<T, A>` over the same tree, with membership, insertion, replacement, removal, extraction, retention, ordered iteration, set relationships, the four ordered set operations, split, and append |
| [`hashmap.md`](hashmap.md) | `std::hashmap`: `HashMap<K, V, S, A>` with its bucket chains, slot vector, free list, load factor, insertion, lookup, removal, iteration, `Default`, and indexed access |
| [`hashset.md`](hashset.md) | `std::hashset`: `HashSet<T, S, A>` over the same table, with membership, insertion, replacement, removal, retention, iteration, the set relationships, and the four set operations |
| [`mem.md`](mem.md) | `swap`, `replace`, `take`, `forget`, `ManuallyDrop<T>`, and `MaybeUninit<T>` |
| [`env.md`](env.md) | `std::env`: the program arguments (`args`, `args_bytes`), variables (`var`, `vars`), process writes (`set_var`, `remove_var`), the `VarError` and `VarWriteError` kinds, empty values, and how bytes without a text form are reported |
| [`time.md`](time.md) | `core::time`: `Duration` (construction from every unit, accessors, checked and saturating arithmetic, and the human and developer presentations), `Timestamp`, the ISO 8601 renderer, and the hosted `std::time` wall clock, `Instant` monotonic readings, and `ClockError` |
| [`logging.md`](logging.md) | `std::log`: `Level` and `LevelFilter`, targets, the logger slot (`set_logger`, `with_logger`, `set_max_level`, `emit`), `Filter` parsing and matching, the `Terminal` and `Json` backends, `Multi` and `Filtered`, and the `error!`/`warn!`/`info!`/`debug!`/`trace!` macros |
| [`panic.md`](panic.md) | `std::panic`: `panic!`, `unreachable!`, `todo!`, `assert!`, `assert_eq!`, `assert_ne!`, and `debug_assert!` — their messages, the failing path, the exit status, and the location a report names |
| [`ptr.md`](ptr.md) | `NonNull<T>`, the null-free pointer wrapper, `drop_in_place`, and the canonical checked-reference `Deref`/`DerefMut` implementations |
| [`alloc.md`](alloc.md) | Hosted allocation: `Layout`, raw allocation and reallocation, `Allocator`, `Global`, `TestAllocator`, and `RawBuffer` |
| [`boxed.md`](boxed.md) | `Box<T: ?Sized, A = Global>`: owned sized and unsized values, slice/string/trait-object constructors, `Deref`/`DerefMut`, safe views, custom allocators, raw ownership, leak, and drop order |
| [`ffi.md`](ffi.md) | `std::ffi`: `CStr`/`CString`, the native `OsStr`/`OsString` platform encoding, construction and conversion errors, UTF-8 and lossy views, raw ownership, and C interop |
| [`io.md`](io.md) | `core::io` and `std::io`: `ErrorKind`/`Error`, the existing `Write`/`FixedBuffer`, `Read`, `Seek`/`SeekFrom`, `BufRead`/`BufReader`, and standard output/error writers |
| [`path.md`](path.md) | `std::path`: borrowed `Path`, owned `PathBuf`, platform lexical rules, `ComponentKind`/`Component`/`Components`, joining, prefixes, lossy display, and allocation failures |
| [`fs.md`](fs.md) | `std::fs`: `File`, `OpenOptions`, metadata/file types/permissions, `ReadDir`/`DirEntry`, directory operations, links, copy/rename/canonicalize, error mapping, and symlink-safe recursive removal |
| [`os.md`](os.md) | `std::os`: Unix `RawFd`/`chmod`/`Metadata::mode`, Windows `RawHandle`, raw ownership rules, and platform differences |
| [`process.md`](process.md) | `std::process`: `Command` stdio type states, typed input validation, `Child`/`DetachedChild`, cached and bounded waits, signals and tree termination, `Output` and multiplexed capture with input, limits, and timeouts, `Drop` cleanup, detach semantics, platform differences, and the typed error model |
| [`vec.md`](vec.md) | The growable `Vec<T, A = Global>`: construction (including `vec!`), capacity, mutation, views, iteration, drops, zero-sized elements, allocators, raw parts, and failure behavior |
| [`string.md`](string.md) | The owned `String<A = Global>`: construction, UTF-8 validation and recovery, views, capacity, mutation, splitting, `Deref<Target = str>`, allocators, and failure behavior |

## Macros

Two declarative macros and the seven panic macros are part of the library:

| Macro | Module | Preludes | Behavior |
|-------|--------|----------|----------|
| `vec![…]` | `std::vec` | std | Builds `Vec<T>` from an empty list, one value, or a comma-separated list with an optional trailing comma; values are evaluated once, in order, and the type comes from the first value |
| `matches!(value, pattern)` | `core::matches` | std and core | `true` when `value` matches `pattern`, optionally with `if guard`; the value is evaluated once and the pattern binds nothing in the caller's scope |
| `error!`, `warn!`, `info!`, `debug!`, `trace!` | `std::log` | std | records one log line or object at the named level; the literal and arguments work as in `println!`, a named argument is a field, and an optional `target:` prefix overrides the caller's module path |
| `panic!`, `unreachable!`, `todo!` | `std::panic` | std | stops the run with the formatted message, `explicit panic`, `internal error: entered unreachable code`, or `not yet implemented` when the call carries none |
| `assert!`, `assert_eq!`, `assert_ne!`, `debug_assert!` | `std::panic` | std | stops the run when the condition fails, reporting the condition as written or both operands; `debug_assert!` is dropped when debug assertions are off |

All of them are ordinary definitions beside the items they produce, so their
templates resolve in their own module and a caller needs no import when the
selected [prelude](../../language/prelude.md) exports them. `matches!` is
available in a `core` package and the rest only where `std` is, because `Vec`
needs an allocator and a report needs `String`; see [`macros.md`](../macros.md)
for the definition and hygiene rules behind them and [`panic.md`](panic.md) for
the assertion family.

```seal
func main() -> i32 {
  let values: Vec<i32> = vec![1, 2, 3];
  if matches!(values.len(), 3 | 4) { 0 } else { 1 }
}
```

## Derives

`std::derive` provides eight `@derive(...)` macros. The hosted prelude exports
them in the macro namespace, so a declaration writes:

```seal
@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Point {
  x: i32,
  y: i32,
}
```

| Derive | Trait | Struct | Enum | Union |
|--------|-------|--------|------|-------|
| `Clone` | `core::clone::Clone` | yes | yes | refused |
| `Copy` | compiler marker | yes | yes | yes |
| `Default` | `core::default::Default` | yes | yes, with one `@default` unit variant | refused |
| `PartialEq` | `core::cmp::PartialEq` | yes | yes | refused |
| `Eq` | `core::cmp::Eq` | yes, with `PartialEq` | yes, with `PartialEq` | yes, with manual `PartialEq` |
| `PartialOrd` | `core::cmp::PartialOrd` | yes | yes | refused |
| `Ord` | `core::cmp::Ord` | yes, with `Eq` and `PartialOrd` | yes, with `Eq` and `PartialOrd` | refused |
| `Hash` | `core::hash::Hash` | yes | yes | refused |

The implementation is ordinary Seal code with the canonical trait path, and
every type parameter receives the bound its derived implementation needs.
[`derive.md`](derive.md) covers the field and variant rules, the `@default`
helper, region parameters, and the compiler diagnostics for invalid
implementations.

## Paths and identity

`core` exposes its `root`, `default`, `option`, `result`, `try_residual`, `str`,
`char`, `ptr`, `mem`, `fmt`, `io`, `time`, `source`, `convert`, `borrow`, `error`,
and `prelude` modules. `std` re-exports `core::default`, `core::option`,
`core::result`, `core::try_residual`, `core::str`, `core::ptr`, `core::mem`,
`core::convert`, `core::borrow`, and `core::error` from its root, and exposes
`alloc`, `boxed`, `derive`, `fmt`, `io`, `log`, `string`, `time`, and `vec` as
its own modules, so these paths all name the same canonical declarations:

```seal
core::default::Default
core::convert::From<T>
core::convert::Into<T>
core::convert::TryFrom<T>
core::convert::TryInto<T>
core::convert::Infallible
core::convert::TryFromIntError
core::convert::CharTryFromError
core::convert::TryFromFloatError
core::convert::AsRef<T>
core::convert::AsMut<T>
core::borrow::Borrow<'a, T>
core::error::Error<'a>
core::option::Option<T>
core::result::Result<T, E>
core::try_residual::OptionResidual
core::try_residual::ResultResidual<E>
core::str::from_utf8
core::ptr::NonNull<T>
core::ptr::drop_in_place
core::mem::swap
core::mem::replace
core::mem::take
core::mem::forget
core::mem::ManuallyDrop<T>
core::mem::MaybeUninit<T>
core::fmt::Format<Human>
core::fmt::write_message
core::io::Write
core::io::WriteError
core::io::FixedBuffer
core::io::Error
core::io::ErrorKind
std::default::Default
std::convert::From<T>
std::convert::Into<T>
std::convert::TryFrom<T>
std::convert::TryInto<T>
std::convert::Infallible
std::convert::TryFromIntError
std::convert::CharTryFromError
std::convert::TryFromFloatError
std::convert::AsRef<T>
std::convert::AsMut<T>
std::borrow::Borrow<'a, T>
std::error::Error<'a>
std::derive::Clone
std::derive::Copy
std::derive::Default
std::derive::Eq
std::derive::Hash
std::derive::Ord
std::derive::PartialEq
std::derive::PartialOrd
std::log::Level
std::log::LevelFilter
std::log::Logger
std::log::Record
std::log::Filter
std::log::FilterError
std::log::Terminal
std::log::Json
std::log::Multi
std::log::Filtered
std::log::set_logger
std::log::with_logger
std::log::set_max_level
std::log::emit
std::option::Option<T>
std::result::Result<T, E>
std::try_residual::OptionResidual
std::try_residual::ResultResidual<E>
std::str::from_utf8
std::ptr::NonNull<T>
std::ptr::drop_in_place
std::mem::swap
std::mem::replace
std::mem::take
std::mem::forget
std::mem::ManuallyDrop<T>
std::mem::MaybeUninit<T>
std::fmt::format_message
std::fmt::ToString
std::io::Stdout
std::io::Stderr
std::io::Error
std::io::ErrorKind
std::io::Write
std::io::WriteError
std::io::FixedBuffer
std::io::Read
std::io::Seek
std::io::SeekFrom
std::io::BufRead
std::io::BufReader
std::io::DEFAULT_BUFFER_CAPACITY
std::env::args
std::env::args_bytes
std::env::var
std::env::vars
std::env::set_var
std::env::remove_var
std::env::VarError
std::env::VarWriteError
std::time::ClockError
std::time::Duration
std::time::Instant
std::time::Timestamp
std::time::now
std::alloc::Layout
std::alloc::Allocator
std::alloc::Global
std::alloc::TestAllocator
std::alloc::RawBuffer
std::boxed::Box
std::ffi::CStr
std::ffi::CString
std::ffi::NulError
std::ffi::FromBytesWithNulError
std::ffi::FromVecWithNulError
std::ffi::IntoStringError
std::ffi::CStringError
std::ffi::OsStr
std::ffi::OsString
std::ffi::OsStringError
std::ffi::OsIntoStringError
std::path::Path
std::path::PathBuf
std::path::ComponentKind
std::path::Component
std::path::Components
std::fs::OpenOptions
std::fs::File
std::fs::FileType
std::fs::Permissions
std::fs::Metadata
std::fs::DirEntry
std::fs::ReadDir
std::fs::open
std::fs::create
std::fs::read
std::fs::read_to_string
std::fs::write
std::fs::metadata
std::fs::symlink_metadata
std::fs::read_dir
std::fs::create_dir
std::fs::create_dir_all
std::fs::remove_file
std::fs::remove_dir
std::fs::remove_dir_all
std::fs::rename
std::fs::copy
std::fs::hard_link
std::fs::symlink
std::fs::read_link
std::fs::canonicalize
std::fs::set_permissions
std::os::RawFd
std::os::RawHandle
std::os::chmod
std::process::Command
std::process::Child
std::process::DetachedChild
std::process::Output
std::process::ChildStdin
std::process::ChildStdout
std::process::ChildStderr
std::process::Inherit
std::process::Null
std::process::Piped
std::process::Redirected
std::process::ProcessId
std::process::ExitCode
std::process::ExitStatus
std::process::Signal
std::process::WaitOutcome
std::process::ProcessError
std::process::ProcessStage
std::process::InputError
std::process::InputField
std::process::StreamKind
std::process::DEFAULT_OUTPUT_LIMIT
std::btreemap::BTreeMap
std::btreemap::Iter
std::btreemap::IterMut
std::btreemap::IntoIter
std::btreemap::Keys
std::btreemap::Values
std::btreemap::ValuesMut
std::btreemap::IntoKeys
std::btreemap::IntoValues
std::btreeset::BTreeSet
std::btreeset::Iter
std::btreeset::IntoIter
std::btreeset::Difference
std::btreeset::Intersection
std::btreeset::Union
std::btreeset::SymmetricDifference
std::hashmap::HashMap
std::hashmap::Iter
std::hashmap::IterMut
std::hashmap::IntoIter
std::hashset::HashSet
std::hashset::Iter
std::hashset::IntoIter
std::hashset::Difference
std::hashset::Intersection
std::hashset::Union
std::hashset::SymmetricDifference
std::vec::Vec
std::vec::TryReserveError
std::vec::Iter
std::vec::IterMut
std::vec::IntoIter
std::string::String
std::string::FromUtf8Error
```

The prelude aliases are canonical too:

```seal
core::prelude::Default
core::prelude::Option<T>
core::prelude::Result<T, E>
core::prelude::Some
core::prelude::None
core::prelude::Ok
core::prelude::Err
std::prelude::Default
std::prelude::Option<T>
std::prelude::Result<T, E>
std::prelude::Some
std::prelude::None
std::prelude::Ok
std::prelude::Err
std::prelude::Vec
std::prelude::String
```

A value of `core::option::Option<i32>` can be returned as
`std::option::Option<i32>` without a conversion, and the same holds for
`Result`. Re-exports are aliases, not new nominal types.

Explicit imports remain valid and take precedence over the prelude:

```seal
use core::option::Option;
use std::result::Result;
```

Importing the same name that the prelude provides is not a collision. The
import wins, and an unused import that only shadows a prelude name still
produces the usual unused-import warning.

## Prelude

`core::prelude` re-exports `Default`, `Option`, `Result`, `Some`, `None`, `Ok`,
and `Err`. `std::prelude` re-exports the same seven names through `core` and
adds `Vec` from `std::vec`, `String` from `std::string`, the five logging
macros from `std::log`, and the seven panic macros from `std::panic`. `NonNull` and `Box`
are not prelude names; import them from `std::ptr` and `std::boxed`. A package
with `implicit-prelude = true` (the default) can therefore write the core names
without an import in both `std` and `core` modes, and the hosted-only `Vec`,
`String`, and `vec!` names in `std` mode:

```seal
func main() -> i32 {
  let value = Some(1); // no `use` in std or core mode
  let missing: Option<i32> = None;
  let number = i32::default();
  0
}
```

`implicit-prelude = false` and `--no-prelude` remove those implicit names while
keeping the library dependency. With `stdlib = "none"` or `--no-stdlib`, bare
`Default`, `Option`, and `Result` are unresolved unless the file declares or
imports them.

## std as a facade

`std` is not a second copy of the core types. Its root re-exports the modules:

```seal
// std/src/lib.sl
public use core::default as default;
public use core::convert as convert;
public use core::borrow as borrow;
public use core::error as error;
public use core::option as option;
public use core::result as result;
public use core::try_residual as try_residual;
public use core::str as str;
public use core::ptr as ptr;
public use core::mem as mem;
```

Its prelude re-exports the item aliases:

```seal
// std/src/prelude.sl
module prelude;

public use core::default::Default;
public use core::option::Option;
public use core::option::Option::{Some, None};
public use core::result::Result;
public use core::result::Result::{Ok, Err};
public use vec::Vec;
public use string::String;
public use log::{debug, error, info, trace, warn};
public use panic::{assert, assert_eq, assert_ne, debug_assert};
public use panic::{panic, todo, unreachable};
```

The root does not re-export `alloc`, `boxed`, `btreemap`, `btreeset`, `env`,
`ffi`, `hashmap`, `hashset`, `vec`, or `string`; those are hosted modules
provided by their own
source files. This keeps one definition of `Default`,
`Option`, and `Result` in the program, whether a file reaches them through
`core`, `std`, or the prelude. It also keeps
the bootstrap honest: `core` and `std` select `stdlib = "none"` and
`implicit-prelude = false`, so neither library injects itself.

## Examples

- [`examples/052_strings.sl`](../../../examples/052_strings.sl) is a
  self-contained program over the primitive string operations, including a
  checked UTF-8 constructor.
- [`examples/057_non_null.sl`](../../../examples/057_non_null.sl) is a
  self-contained `NonNull` program over null rejection, copying, both
  constructors, and thin and fat pointees.
- [`examples/060_try_operator.sl`](../../../examples/060_try_operator.sl)
  exercises `?` on `Option` and `Result`, nested propagation, and the `ok_or`,
  `map_err`, and `ok` conversions.
- [`examples/064_allocator.sl`](../../../examples/064_allocator.sl) exercises the
  `std::alloc::Allocator` contract through generic dispatch, custom allocator
  state, zero-size allocation, and deterministic failure.
- [`examples/065_global_allocator.sl`](../../../examples/065_global_allocator.sl)
  exercises the zero-sized `Global` backend, generic dispatch, alignment, and
  zero-size allocation.
- [`examples/066_test_allocator.sl`](../../../examples/066_test_allocator.sl)
  exercises deterministic allocation failure, live-block accounting, rollback,
  and zero-size attempts.
- [`examples/stdlib/tests/vec.sl`](../../../examples/stdlib/tests/vec.sl) covers
  the growable `Vec` surface, allocator accounting, iterators, and drops.
- [`examples/stdlib/tests/btreemap.sl`](../../../examples/stdlib/tests/btreemap.sl)
  covers the ordered map: lookup, replacement, indexed access, extremes,
  ordered iteration, mutable and owning iterations, rebalancing under many
  removal orders, retention, append and split, clone, drop accounting, and
  allocator accounting.
- [`examples/stdlib/tests/btreeset.sl`](../../../examples/stdlib/tests/btreeset.sl)
  covers the ordered set: membership, replacement, removal, extraction,
  rebalancing, retention, ordered iteration, set relationships, the four
  ordered set operations, append and split, clone, drop accounting, and
  allocator accounting.
- [`examples/stdlib/tests/hashset.sl`](../../../examples/stdlib/tests/hashset.sl)
  covers the set surface: membership, replacement, removal, retention with its
  temporary block, growth, both iterators, the four set operations, and element
  drop accounting.
- [`examples/stdlib/tests/string.sl`](../../../examples/stdlib/tests/string.sl)
  covers the owned `String` surface, UTF-8 errors, allocator accounting, and
  allocation failure.
- [`examples/stdlib/tests/ffi.sl`](../../../examples/stdlib/tests/ffi.sl)
  covers `CStr` and `CString`: both scans, every error variant, UTF-8 and lossy
  conversion, allocator failure and accounting, raw ownership, and C interop.
- [`examples/083_env.sl`](../../../examples/083_env.sl) is the
  process-environment tour: the arguments after the program path, one variable,
  the full table, and the `set_var`/`remove_var` round trip.
- [`examples/068_box.sl`](../../../examples/068_box.sl) exercises the owned
  sized `Box` surface, default and custom allocators, safe views, extraction,
  drop order, allocation failure, raw ownership, leak, zero-sized payloads, and
  nesting. [`examples/076_box_dst.sl`](../../../examples/076_box_dst.sl) covers
  slice, string, and trait-object boxes, element drop order, custom allocator
  accounting, and raw metadata round trips.
- [`examples/071_variant_constructors.sl`](../../../examples/071_variant_constructors.sl)
  imports `Some`, `None`, `Ok`, and `Err` explicitly and uses them as
  constructors and patterns.
- [`examples/072_glob_imports.sl`](../../../examples/072_glob_imports.sl) mixes a
  module glob, an enum glob, a local enum, and explicit shadowing.
- [`examples/stdlib`](../../../examples/stdlib/) selects `std`, uses the hosted
  prelude, and exercises the `core::default`, `core::str`, `core::ptr`,
  `core::mem`, `std::ffi`, `Default`, `Option`, `Result`, `Vec`, and `String`
  surfaces from its main program and tests.
- [`examples/core-only`](../../../examples/core-only/) selects `core` and uses
  the same names without the hosted package.

Both projects run with `seal run --bin <name> --project .` and test `Some`,
`None`, `Ok`, `Err`, canonical propagation, and the explicit conversions with
`seal test --project .`. `--bin` selects the program when the package also has
test targets.
