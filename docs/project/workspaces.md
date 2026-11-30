# Workspaces, packages, and targets

This chapter is the practical guide to organizing Seal code. It connects the
language module rules in [`../language/modules.md`](../language/modules.md)
with the project model in [`manifest.md`](manifest.md) and the commands in
[`cli.md`](cli.md).

The short version:

- a **module** is a namespace inside a package;
- a **package** is the unit of source organization, visibility, dependencies,
  and public API;
- a **target** is one artifact, executable, library, test, benchmark, example,
  or generator inside a package;
- a **workspace** is a `seal.toml` with `[project]` and zero or more member
  packages.

Use modules to organize one package. Use packages to share code or to give an
application its own dependency and API boundary. Use targets to produce
different artifacts from one package.

## Contents

1. [The mental model](#1-the-mental-model)
2. [A small package with modules](#2-a-small-package-with-modules)
3. [A workspace with apps and shared libraries](#3-a-workspace-with-apps-and-shared-libraries)
4. [Several apps in one package](#4-several-apps-in-one-package)
5. [Package sources and target sources](#5-package-sources-and-target-sources)
6. [Imports, aliases, and integration tests](#6-imports-aliases-and-integration-tests)
7. [Visibility and the public API](#7-visibility-and-the-public-api)
8. [Selection commands](#8-selection-commands)
9. [Diagnostics worth knowing](#9-diagnostics-worth-knowing)
10. [Checklist for a new workspace](#10-checklist-for-a-new-workspace)

## 1. The mental model

| Concept | What it owns | What it decides |
|---------|--------------|-----------------|
| Workspace root | The root `seal.toml` with `[project]` | Members, `default-members`, the lockfile, and the project root |
| Package | One `[package]` manifest, one source set, one dependency graph, one public API | Source, visibility, dependency, and API boundary |
| Target | A `[targets.<name>]` table, or an inferred target | Artifact kind, entry function, source set, and output |
| Module | A `module path::to::module;` declaration and the files that declare it | Item names and paths inside one package |
| Dependency | A path or registry edge in `[dependencies]` | Which other packages are reachable, through which import alias |

A package has a root module named `root`. Its files can be split into modules,
and several files can be fragments of one module. A target compiles a set of
files from one package. It does not create a separate module namespace: two
targets that compile `module app::util;` are compiling the same module path in
different compilations.

The important boundaries are:

1. **Modules do not create package boundaries.** A `private` item is visible in
   its module and descendant modules; `internal` is visible anywhere in the same
   package. Neither crosses into another package.
2. **Packages do not share source files.** A dependency consumes the public API
   of another package, not its files.
3. **Targets do not share explicitly assigned source files.** If two targets
   name the same file in `sources`, loading fails with `E8003`. Tests, benches,
   and examples can add helper files with `include`; that is the only supported
   sharing path.
4. **The root package is implicit.** A root manifest with both `[project]` and
   `[package]` has a package at the project root. It does not need to appear in
   `members` and it is included by `--workspace`.
5. **Dependencies use package aliases.** The key in `[dependencies]` is the
   first segment of an import. It must be a valid Seal identifier; a package's
   declared name may contain a hyphen, so use an underscore alias when needed.

## 2. A small package with modules

This is the normal shape for a small application. It has one package, one
binary target, and several module files.

```text
math-app/
  seal.toml
  src/
    main.sl
    math.sl
    math_extra.sl
    numbers.sl
```

```toml
# seal.toml
[project]
name = "math-app"
language = "0.1"

[package]
name = "math-app"
version = "0.1.0"
edition = "2026"
```

```seal
// src/main.sl
// No module declaration: this file belongs to the package root.

use app::math::add;
use app::numbers::base;

func main() -> i32 {
  add(base(), 2)
}
```

```seal
// src/math.sl
module app::math;

internal func add(left: i32, right: i32) -> i32 {
  twice(left) + right
}
```

```seal
// src/math_extra.sl
module app::math;

// A second fragment of the same module. It shares `app::math`'s namespace.
internal func twice(value: i32) -> i32 {
  value + value
}
```

```seal
// src/numbers.sl
module app::numbers;

internal func base() -> i32 {
  20
}
```

```console
$ seal check --project math-app
$ seal run --project math-app
$ echo $?
42
```

What this demonstrates:

- A file without a `module` declaration contributes to the package root.
- `module app::math;` creates the parent module `app` implicitly.
- `src/math.sl` and `src/math_extra.sl` are fragments of one module; their items
  are merged and cannot use duplicate names.
- `use` paths are absolute and file-scoped. `src/main.sl` imports both modules
  explicitly; importing a name in one fragment does not make it available in
  another.
- `internal` is enough for the root file to call `app::math::add` and
  `app::numbers::base`: all three files are in the same package.
- There is no directory-to-module mapping. The directory layout is a project
  convention, not a language rule.

## 3. A workspace with apps and shared libraries

The workspace below has two executable packages and two reusable libraries.
`apps/api` is the default member; `apps/worker` and both libraries are built
when the workspace is selected.

```text
acme/
  seal.toml
  apps/
    api/
      seal.toml
      src/main.sl
      tests/smoke.sl
    worker/
      seal.toml
      src/main.sl
  libs/
    shared/
      seal.toml
      src/lib.sl
      src/math.sl
      src/facade.sl
      tests/integration.sl
      tests/support.sl
    obs/
      seal.toml
      src/lib.sl
      tests/integration.sl
```

### Root manifest

```toml
# acme/seal.toml
[project]
name = "acme"
language = "0.1"
members = ["apps/*", "libs/*"]
default-members = ["apps/api"]
```

`members` discovers the packages below `apps/` and `libs/`. The root has no
`[package]` table, so there is no root package. A root package is allowed
when the application lives at the project root:

```toml
[project]
name = "acme"
language = "0.1"
members = ["apps/*", "libs/*"]

[package]
name = "acme-cli"
version = "0.1.0"
edition = "2026"
```

That root package does not appear in `members`, is selected by default when
`default-members` is absent, and is included by `--workspace`. In the main
example, `default-members` makes
`seal build`, `seal check`, `seal run`, and `seal test` start from `apps/api`
when no explicit package selection is given. `seal run` needs exactly one
binary target and ignores test targets, so the examples below use
`-p api --bin api` when a package has several binaries.

### Shared library

```toml
# acme/libs/shared/seal.toml
[package]
name = "shared"
version = "0.1.0"
edition = "2026"

[package.api]
expose = ["root", "math", "facade"]

[targets.lib]
kind = "lib"

[targets.integration]
kind = "test"
sources = ["tests/integration.sl"]
include = ["tests/support.sl"]
```

```seal
// acme/libs/shared/src/lib.sl
public func answer() -> i32 {
  42
}
```

```seal
// acme/libs/shared/src/math.sl
module math;

public func double(value: i32) -> i32 {
  value * 2
}
```

```seal
// acme/libs/shared/src/facade.sl
module facade;

public use math::double;
```

The `[targets]` table disables automatic test and artifact discovery. The
library target is declared explicitly as `[targets.lib]` to make the result
obvious; a test-only table would still recover the conventional `src/lib.sl`
base, but an explicit table is clearer in a shared library. The test target
gets `tests/integration.sl` as its source set and `tests/support.sl` as an
additional `include` file.

`[package.api] expose` publishes `root`, `math`, and `facade`. The facade is a
public re-export, so consumers can use either
`shared::math::double` or `shared::facade::double`. Exposing `facade` alone is
not enough: the canonical target module `math` must also be exposed (`E2093`).

### Integration test and included helper

```seal
// acme/libs/shared/tests/support.sl
func add_one(value: i32) -> i32 {
  value + 1
}
```

```seal
// acme/libs/shared/tests/integration.sl
use shared::answer;
use shared::math::double;

test func public_api_is_usable_from_an_integration_package() {
  assert_eq(answer(), 42);
  assert_eq(double(21), 42);
  assert_eq(add_one(answer()), 43);
}
```

The integration target is a separate package. It depends on `shared`, so it
uses the package-name alias `shared`, not `root`. `root` inside an integration
test names the test package's own root (the one that contains
`integration.sl` and the included `support.sl`), not the library root. The
included support file is part of the test package, so its root function
`add_one` is callable without an import.

### Observability library

```toml
# acme/libs/obs/seal.toml
[package]
name = "obs"
version = "0.1.0"
edition = "2026"

[dependencies]
shared = { path = "../shared" }

[package.api]
expose = ["root"]
```

```seal
// acme/libs/obs/src/lib.sl
use shared::answer;
use shared::math::double;

public func describe() -> i32 {
  double(answer())
}
```

```seal
// acme/libs/obs/tests/integration.sl
use obs::describe;

test func dependency_chain_is_visible() {
  assert_eq(describe(), 84);
}
```

`obs` is a normal library package. Its dependency on `shared` is private to its
implementation; consumers of `obs` do not need to depend on `shared` unless they
import `shared` themselves.

### API executable

```toml
# acme/apps/api/seal.toml
[package]
name = "api"
version = "0.1.0"
edition = "2026"

[dependencies]
shared = { path = "../../libs/shared" }
obs = { path = "../../libs/obs" }
```

```seal
// acme/apps/api/src/main.sl
use shared::facade::double;
use obs::describe;

func main() -> i32 {
  double(describe()) - 168
}
```

```seal
// acme/apps/api/tests/smoke.sl
@test
func binary_package_has_an_integration_test() {
  assert_eq(1 + 1, 2);
}
```

`apps/api` is a binary package. Its `tests/smoke.sl` is an integration-style
test package inferred from the file. It can declare its own tests and imports,
but it cannot import the binary package itself: a binary has no library target
to expose. Put reusable code in a library package, or declare an explicit test
target over the binary source when the test needs the binary's code.

### Worker executable

```toml
# acme/apps/worker/seal.toml
[package]
name = "worker"
version = "0.1.0"
edition = "2026"

[dependencies]
shared = { path = "../../libs/shared" }
```

```seal
// acme/apps/worker/src/main.sl
use shared::answer;

func main() -> i32 {
  answer() - 42
}
```

### Running the workspace

```console
$ seal build --project acme
# builds apps/api, the default member

$ seal build --project acme --workspace
# builds api, worker, shared, and obs

$ seal run --project acme -p api --bin api
# runs apps/api; `--bin` is resolved inside the selected package

$ seal run --project acme -p worker
# runs the only binary target of apps/worker

$ seal test --project acme -p shared
# runs shared's test targets

$ seal test --project acme --workspace
# runs every selected test target in the workspace

$ seal graph modules --project acme
# prints module nodes and cross-package import edges
```

The expected successful runs end with status `0`: `api` computes
`double(describe()) - 168`, and `worker` computes `answer() - 42`.

If the workspace has no root package and no `default-members`, a bare
`seal build` is ambiguous:

```console
$ seal build --project acme
error[E8005]: the project has several packages; select one with `-p <PACKAGE>` or `--workspace`
```

If the root manifest also has a `[package]` table and no `default-members`, the
root package is selected by default; members are not selected until `-p` or
`--workspace` names them.

## 4. Several apps in one package

A package may declare several binary targets. Each target can have its own
source set:

```text
multi-app/
  seal.toml
  src/
    api.sl
    worker.sl
  extra/
    helper.sl
```

```toml
# multi-app/seal.toml
[project]
name = "multi-app"
language = "0.1"

[package]
name = "multi-app"
version = "0.1.0"
edition = "2026"

[targets.api]
kind = "bin"
entry = "apps::api::main"
sources = ["src/api.sl", "extra/helper.sl"]

[targets.worker]
kind = "bin"
entry = "apps::worker::main"
sources = ["src/worker.sl"]
```

```seal
// src/api.sl
module apps::api;

use apps::api::helper::suffix;

func main() -> i32 {
  suffix()
}
```

```seal
// extra/helper.sl
module apps::api::helper;

internal func suffix() -> i32 {
  7
}
```

```seal
// src/worker.sl
module apps::worker;

func main() -> i32 {
  43
}
```

```console
$ seal check --project multi-app
$ seal run --project multi-app -p multi-app --bin api
$ echo $?
7

$ seal run --project multi-app -p multi-app --bin worker
$ echo $?
43
```

The two targets have disjoint explicit source sets. `api` sees
`extra/helper.sl`; `worker` does not. This is how one package can hold several
independent applications.

`target.sources` is the target's complete source set. It **replaces**
`package.sources` for that target; it does not add to it. In the example,
`extra/helper.sl` is outside the default `src/**/*.sl` glob but is still part of
`api` because `target.sources` names it explicitly.

If two targets explicitly assign the same file, loading fails:

```text
error[E8003]: the targets `api` and `worker` both claim `src/shared.sl`;
share files through `include` on a test, bench, or example
```

Shared runtime code therefore belongs in a library package. `include` is only
for test, bench, and example helper files; it does not share a file between two
binary targets.

A target that omits `sources` uses `package.sources`. Several such targets can
compile the same package source set, but each compilation still contains all of
those files; this is convenient for a small set of binaries and risky for large
applications. Prefer explicit source sets or separate packages as the project
grows.

`seal run` without `--bin` selects binary targets only; test and benchmark
targets never enter the default run selection. A package with two binaries is
still ambiguous (`E8103`), so use `-p <package> --bin <target>` for multi-app
packages.

## 5. Package sources and target sources

| Setting | Meaning |
|---------|---------|
| `package.sources` | Default source globs for targets that omit `sources`; default `src/**/*.sl`. |
| `package.exclude` | Removes matching files from the package source set. |
| `target.sources` | Complete source set for one target; replaces the package default. |
| `target.extra-sources` | Additional source globs for one target; keeps the inherited or declared set. |
| `target.include` | Additional helper files for a test, bench, or example target. |
| `target.entry` | The top-level function a `bin`, `example`, or `generator` target runs. |
| `target.reuse` | A library target reused by a unit-style test target. |

A source glob that matches no file is `E8004`. Absolute paths, `..`, and
symlinks that leave the package are rejected.

When a manifest has a `[targets]` table, automatic test and benchmark
discovery is off. That means:

- `tests/*.sl` and `benches/*.sl` no longer create targets by themselves;
- every test, bench, and example target must be declared explicitly;
- if the table has no artifact target, the conventional `src/main.sl` or
  `src/lib.sl` base is recovered;
- an explicit base target controls its name, entry, profile, and source set;
- an explicit `bin` target must name `entry`; a missing entry is `E2087`.

This is the most common source of confusion after adding a test target to a
package that previously relied on inference. The conventional base is kept,
but declaring it explicitly makes custom names and entries obvious.

## 6. Imports, aliases, and integration tests

The first segment of an absolute import is one of:

- `root`, the current package root;
- a top-level module of the current package;
- a dependency alias from `[dependencies]`.

A dependency key is an alias and must be a valid identifier. The package's
declared name may contain hyphens; if it does, choose an underscore alias:

```toml
[dependencies]
hyphen_lib = { path = "../../libs/hyphen-lib" }
```

```seal
use hyphen_lib::answer;

func main() -> i32 {
  answer()
}
```

The same normalization applies to the implicit dependency of an integration
test on its library package. A package named `lib-tests` is imported as
`lib_tests` from `tests/*.sl`:

```seal
use lib_tests::answer;
use lib_tests::math::double;
```

For a binary-only package, a `tests/*.sl` file is its own test package. It does
not receive an alias to the binary package; use a library package for code that
tests must import.

## 7. Visibility and the public API

`internal` is package-wide. It is the right tool for code shared by modules and
targets inside one package, but it is invisible to another package.

When two applications must share code, put that code in a library package and
publish a deliberate API:

```toml
[package.api]
expose = ["root", "math", "facade"]
```

Then:

- a `public` item in an exposed module is reachable by other packages;
- a `public` item in an unexposed module is `E2080`;
- `public use` publishes an alias or facade, but its target module must also be
  exposed (`E2093`);
- a dependency can use only the public API; `internal` and `private` items are
  not reachable across the package boundary (`E2072`).

A facade is the recommended way to keep a large library's internal module
layout private:

```seal
// shared/src/facade.sl
module facade;

public use math::double;
```

```seal
// consumer
use shared::facade::double;
```

The alias has the same identity as the canonical target; it does not create a
second function.

## 8. Selection commands

| Goal | Command |
|------|---------|
| Build the default selection | `seal build` |
| Check one package | `seal check -p api` |
| Build every member and the root package | `seal build --workspace` |
| Exclude a package | `seal build --workspace --exclude worker` |
| Build one named target | `seal build api` |
| Run one executable | `seal run -p api --bin api` |
| Run the only executable of a package | `seal run -p worker` |
| Test one package | `seal test -p shared` |
| Test the whole workspace | `seal test --workspace` |
| Print module import edges | `seal graph modules` |
| Print package instances | `seal tree` |
| Explain a selected package/features | `seal why -p api` |

Selection precedence is:

1. an explicit `-p <PACKAGE>` and/or positional target;
2. `--workspace`, or the declared `default-members`;
3. otherwise the root package, if the root manifest has `[package]`;
4. otherwise `E8005` because the workspace has several packages.

`--workspace` includes the root package when one exists. `--exclude` removes a
package from the selection by name.

`--bin` selects a target inside the selected package. When the workspace has
several applications, use `-p <package> --bin <target>` rather than relying on
a global target name.

## 9. Diagnostics worth knowing

| Code | Situation |
|------|-----------|
| `E2080` | A public item is in a module that is not exposed. |
| `E2081` | The API names a module the package does not declare. |
| `E2087` | A target entry does not resolve to a top-level function. |
| `E2093` | A public re-export reaches an unexposed target module. |
| `E2073` | An import names an unknown module, dependency, or item. |
| `E2072` | A package tries to use an item that is not visible. |
| `E8003` | Two targets explicitly claim the same source file. |
| `E8004` | A source glob matched no files. |
| `E8005` | The project has several packages and no selection was made. |
| `E8103` | `seal run` sees more than one binary target. |

The full diagnostic list is in [`manifest.md`](manifest.md); use
`sealc explain <CODE>` for the long description.

## 10. Checklist for a new workspace

1. Put the workspace root `seal.toml` at the top; declare `[project]`.
2. Add `members` globs for `apps/*` and `libs/*`.
3. Choose `default-members` when a bare `seal build` should build one app.
4. Give each app its own `[package]` and a `bin` target.
5. Put shared code in a library package with an explicit `[package.api]`.
6. Give every library a `[targets.lib]` when the package also declares any
   other target.
7. Use dependency aliases that are valid identifiers; use underscores for
   hyphenated package names.
8. Put unit tests in the library source and integration tests in `tests/`.
9. Use `include` for integration-test helper files.
10. Run `seal metadata`, `seal tree`, and `seal graph modules` before adding
    more targets; they expose the resolved source sets and dependencies.

## Related chapters

- [`../language/modules.md`](../language/modules.md): module declarations,
  imports, visibility, re-exports, cycles, and `cfg`.
- [`manifest.md`](manifest.md): every manifest field, target kind, dependency,
  feature, and profile.
- [`dependencies.md`](dependencies.md): path and registry resolution, aliases,
  lockfile, and features.
- [`cli.md`](cli.md): command syntax and selection flags.
- [`../language/testing.md`](../language/testing.md): unit and integration test
  targets, discovery, filters, and reports.
