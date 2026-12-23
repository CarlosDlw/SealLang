# The standard library

The Seal standard library is a directory of ordinary Seal packages described by
one `stdlib.toml`. The compiler locates and validates that directory, computes a
stable digest over its contents, and injects the selected packages into every
compile plan. The library is not a project dependency: it does not appear in
`seal.lock`, `seal vendor`, `seal tree`, or dependency metadata.

The initial release ships two packages:

- `core` has no operating-system, heap, or runtime dependency;
- `std` is the hosted facade and depends on `core`.

Both are compiled from source for each plan. There is no precompiled standard
library and no registry interaction.

## Layout

```text
stdlib/
├── stdlib.toml
├── core/
│   ├── seal.toml
│   └── src/
│       ├── lib.sl
│       ├── default.sl
│       ├── default/
│       │   ├── containers.sl
│       │   ├── pointers.sl
│       │   └── tuples.sl
│       ├── option.sl
│       ├── result.sl
│       ├── try_residual.sl
│       ├── from_str.sl
│       ├── from_str/
│       │   ├── decimal.sl
│       │   ├── integer.sl
│       │   ├── magnitude.sl
│       │   └── scalar.sl
│       ├── clone.sl
│       ├── clone/
│       │   ├── aggregate.sl
│       │   ├── scalar.sl
│       │   └── text.sl
│       ├── cmp.sl
│       ├── cmp/
│       │   ├── number.sl
│       │   ├── scalar.sl
│       │   └── text.sl
│       ├── hash.sl
│       ├── hash/
│       │   └── scalar.sl
│       ├── str.sl
│       ├── str/
│       │   ├── bytes.sl
│       │   ├── chars.sl
│       │   ├── compare.sl
│       │   ├── parse.sl
│       │   ├── search.sl
│       │   ├── split.sl
│       │   ├── trim.sl
│       │   └── two_way.sl
│       ├── ptr.sl
│       ├── mem.sl
│       ├── char.sl
│       ├── convert.sl
│       ├── convert/
│       │   └── numeric.sl
│       └── prelude.sl
└── std/
    ├── seal.toml
    └── src/
        ├── lib.sl
        ├── prelude.sl
        ├── alloc.sl
        ├── boxed.sl
        ├── vec.sl
        ├── vec/
        │   ├── capacity.sl
        │   ├── iter.sl
        │   ├── mutation.sl
        │   └── traits.sl
        ├── btreemap.sl
        ├── btreemap/
        │   ├── access.sl
        │   ├── clone.sl
        │   ├── filter.sl
        │   ├── insert.sl
        │   ├── iteration.sl
        │   ├── remove.sl
        │   └── traits.sl
        ├── btreeset.sl
        ├── btreeset/
        │   ├── access.sl
        │   ├── algebra.sl
        │   ├── clone.sl
        │   ├── insert.sl
        │   ├── iteration.sl
        │   ├── remove.sl
        │   └── traits.sl
        ├── hashmap.sl
        ├── hashmap/
        │   ├── access.sl
        │   ├── insert.sl
        │   ├── iteration.sl
        │   ├── remove.sl
        │   └── traits.sl
        ├── hashset.sl
        ├── hashset/
        │   ├── access.sl
        │   ├── algebra.sl
        │   ├── clone.sl
        │   ├── insert.sl
        │   ├── iteration.sl
        │   ├── remove.sl
        │   └── traits.sl
        ├── process.sl
        ├── process/
        │   ├── child.sl
        │   ├── command.sl
        │   ├── error.sl
        │   ├── output.sl
        │   ├── status.sl
        │   └── stdio.sl
        └── alloc/
            ├── allocator.sl
            ├── buffer.sl
            ├── error.sl
            ├── ffi.sl
            ├── global.sl
            ├── heap.sl
            ├── layout.sl
            └── test_allocator.sl
```

Every package directory contains its own `seal.toml` and source tree. `core`
defines the `Default` trait and its core implementations in `default`, the
`Clone` contract with its scalar, text, aggregate, and container
implementations in `clone`, `Option`
and `Result` in `option` and `result`, their canonical `Try` and `FromResidual`
implementations and marker residuals in `try_residual`, the
`EntryReturn` implementation that turns a returned `Result` into `0` for `Ok`
and `1` for `Err` in `result`, the `str` surface in
`str` and its submodules, `NonNull` and `drop_in_place` in `ptr`, `swap`,
`replace`, `take`, the safe `forget` wrapper, `ManuallyDrop`, and `MaybeUninit`
in `mem`, the `FromStr` contract with `str::parse` and its scalar
implementations in `from_str`, the `PartialEq`, `Eq`, `PartialOrd`, and `Ord`
contracts with `Ordering` in `cmp`, the `Hash` and `Hasher` contracts with the
SipHash-1-3 `DefaultHasher` in `hash`, the `From`, `Into`, `TryFrom`, and
`TryInto` contracts with `Infallible` and the conversion error types in
`convert`, the primitive numeric, character, and float conversion matrix in
`convert/numeric`, and an internal `char` helper, then
exposes those modules plus its prelude. `std` re-exports those modules from its
root, re-exports `Clone`, `Default`, `Option`, `Result`, `Some`, `None`, `Ok`, and
`Err` from its prelude, and exposes its own `alloc`, `boxed`, `btreemap`,
`btreeset`, `vec`, `hashmap`, and `hashset` modules.
`std::vec` contains the growable `Vec<T, A = Global>`, its capacity, mutation,
iterator, drop, deref, and indexing layers, and the fallible
`TryReserveError`; `Vec` is also re-exported by `std::prelude`. `std::btreemap`
contains `BTreeMap<K, V, A = Global>`: ordered entry and node arenas, node
bounds and splits, removal rebalancing, lookup, extremes, ordered shared,
mutable, and owning iteration, retention, `append`, `split_off`, `Default`,
`Clone`, and `Index`/`IndexMut` over a key view. `std::btreeset` contains
`BTreeSet<T, A = Global>` over the same tree: membership, `get`, insertion,
replacement, removal, extraction, retention, ordered iteration, set
relationships, the four ordered set operations, `append`, `split_off`,
`Default`, and `Clone`. `std::hashmap`
contains `HashMap<K, V, S = DefaultBuildHasher, A = Global>`: the bucket chains,
the slot vector with its free list, growth under the three-quarter load factor,
insertion, lookup, removal, shared and exclusive iteration, the owning iterator,
`Default`, `Clone`, and `Index`/`IndexMut` over a key view. `std::hashset`
contains `HashSet<T, S = DefaultBuildHasher, A = Global>`: membership, `get`,
`insert`, `replace`, `remove`, `take`, `retain`, shared and owning iteration, the
set relationships, and the four set operations over a copied cursor. `std::process` owns the process module: `Command` standard-stream type states,
typed input validation, `Child`/`DetachedChild` and waits, signals and process
tree cleanup, `Output` and the multiplexed capture engine with per-stream
limits and monotonic deadlines, platform encoding, and the typed `ProcessError`
model. `std::alloc` contains the validated layout
and error types, the private runtime ABI declarations, the unsafe allocation
wrappers, the `Allocator` backend contract with allocation, reallocation, and
release, `Global`, `TestAllocator`, and `RawBuffer`. `std::boxed` contains the
owning `Box<T: ?Sized, A = Global>` and its slice, string, and trait-object
constructors, safe views, extraction, raw-owner, and leak operations; it also
implements the compiler-provided `Deref`/`DerefMut` protocols for `Box`, while
`core::ptr` supplies their canonical checked-reference implementations. The module files are
listed in `std/seal.toml` under
`[package.api] expose = ["root", "prelude", "alloc", "boxed", "btreemap", "btreeset", "vec", "hashmap", "hashset", "process"]`. Both manifests set
`stdlib = "none"` and `implicit-prelude = false` so the library never injects
itself. Both package manifests also declare `edition = "2026"`. The language
surface is documented in
[`../language/stdlib/`](../language/stdlib/README.md).

## Descriptor

```toml
format = 1
language = "0.1"
version = "0.1.0"
packages = ["core", "std"]
digest = "52d66ee249b3ce2c5a02ea1ea3f9cb0ad80bc465f1fb02e0ad2043c9b52c3fc9"

[prelude]
std = "std::prelude"
core = "core::prelude"
```

- `format` versions the descriptor schema. This compiler understands format
  `1`; another format is `E8135`.
- `language` must be the language version the compiler implements (`E8134`).
- `version` is the standard-library semantic version.
- `packages` is the closed, dependency-ordered package list.
- `[prelude]` maps a mode's package name to its prelude module. The module path
  is written `package::module`.
- `digest` is the BLAKE3 digest of the descriptor fields, every package
  manifest, every source file, and every internal dependency edge. Absolute
  paths, modification times, owners, and permissions are excluded, so the same
  tree has the same digest after being copied or installed.

Unknown descriptor fields are rejected. A package name is lowercase ASCII
letters, digits, `_`, or `-`. Every package directory must be a real directory,
every manifest must name the directory it lives in, and every listed source must
be a regular UTF-8 file inside the standard-library root (`E8139`). Symlinks are
not followed. Internal dependencies are path dependencies between listed
packages; a duplicate package, a missing target, an unsupported option, a path
pointing at the wrong directory, or a cycle is `E8137`.

## Modes

A package selects a mode in its manifest:

```toml
[package]
name = "kernel"
version = "0.1.0"
edition = "2026"
stdlib = "core"        # "std" | "core" | "none"
implicit-prelude = true
```

- `std` injects `core` and `std` and selects `std::prelude`.
- `core` injects only `core` and selects `core::prelude`.
- `none` injects nothing and requires no installation.
- Without `stdlib`, a hosted target receives `std` and a target with
  `runtime = "none"` receives `core`.
- `stdlib = "std"` on a target with `runtime = "none"` is `E8138`.
- `implicit-prelude = false` keeps the library dependency but injects no names.
  `seal --no-prelude` does the same for one build.

Every package that selects a mode gains the `core` dependency alias, and a `std`
package also gains `std`. Those aliases are reserved: a user package or
dependency alias named `core` or `std` is `E8136`.

`sealc` selects the same modes for one file:

```console
$ sealc check main.sl                 # std
$ sealc check --core-only main.sl     # core
$ sealc check --no-stdlib main.sl     # none
$ sealc check --no-prelude main.sl    # std without implicit names
```

`--plan-file` uses the modes recorded in the plan and ignores `--core-only` and
`--no-stdlib`.

## plan v4

`CompilePlan` version 4 carries the standard-library identity, the edition of
every package, and the optional harness label of an integration harness
package:

```json
{
  "version": 4,
  "stdlib": {
    "language": "0.1",
    "version": "0.1.0",
    "digest": "ae185e9a..."
  },
  "packages": [
    {
      "name": "app",
      "edition": "2026",
      "stdlib": "std",
      "prelude": { "stdlib": "std", "module": "prelude" }
    }
  ]
}
```

The plan contains no absolute standard-library path and no sources. The driver
loads the local installation, verifies language, version, and digest, and only
then injects the packages. A user package's prelude may name another user
package (`"package": 0`) or a standard-library package (`"stdlib": "std"`).
Version 3 plans have no harness labels and load as single-package harnesses;
version 2 plans have no per-package edition; the driver upgrades every package
to `Edition::CURRENT` in memory. Version 1 plans are read as `stdlib = "none"`
with no prelude, preserving the behaviour they were written for.

Injection preserves user package indexes: `seal tree` and every API surface see
the same user packages in the same order. Standard-library packages are placed
first in the HIR plan, user dependencies are remapped, and the primary package
index is adjusted. An API snapshot covers the compiled package only, so the
library's own implementations, such as `EntryReturn for Result<T, E>` in
`core::result`, never appear in a project's snapshot; a project's public
implementation of the same compiler-provided trait does appear, with its
methods, and semver classifies an added implementation as a minor change. A plan that selects a mode without an identity, or names both
prelude sources, is `E8141`; a plan whose identity differs from the installed
library is also `E8141`.

## Location

The loader searches, in order:

1. `SEAL_STDLIB`, which must point at the directory containing `stdlib.toml`;
2. `<prefix>/lib/seal/stdlib/<language>`;
3. `<prefix>/share/seal/stdlib/<language>`;
4. a development fallback next to the workspace (`<repo>/stdlib`).

`<prefix>` is the parent of the directory containing the running executable.
The executable path is canonicalized first, so invoking a symlink does not
change the sysroot. An invalid `SEAL_STDLIB` is `E8133` and never falls back
silently.

Inspect the selected tree with:

```console
$ seal stdlib path
$ seal stdlib version
$ seal stdlib verify
```

`seal stdlib verify` recomputes the digest and reports `E8140` when a manifest
or source changed. `seal doctor` reports the root, language, version, digest,
packages, and the hosted and freestanding default modes.

## Cache and reproducibility

The standard-library digest is part of the compile plan and therefore of the
frontend action key. Changing any manifest or source changes the digest and
invalidates cached frontend and build actions; changing only a modification
time does not. The action also hashes every standard-library source file
explicitly, so a broken installation cannot serve stale bytes.

Standard-library diagnostics and debug locations use `<stdlib>/...` identities,
never the installation path. Two builds in different directories with the same
standard library are byte-identical inputs to the same action keys.

## Diagnostics

| Code | Meaning |
|---|---|
| `E8133` | The standard library could not be located. |
| `E8134` | The standard library targets another language version. |
| `E8135` | The descriptor is malformed or the digest does not match. |
| `E8136` | A user package or dependency alias uses `core` or `std`. |
| `E8137` | The package list, internal dependencies, or graph are invalid. |
| `E8138` | A mode conflicts with the target runtime. |
| `E8139` | A package, manifest, source, or path is invalid. |
| `E8140` | `seal stdlib verify` found a mismatch. |
| `E8141` | The plan and the installed standard library differ or contradict. |
| `E8142`–`E8149` | Reserved. |
