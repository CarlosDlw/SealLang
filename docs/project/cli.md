# The `seal` command line

`seal` discovers a project, builds a versioned compile plan, and invokes the
compiler in-process. `sealc` remains the low-level single-file driver.

## Creating a project

```console
$ seal new demo --yes
$ seal new library --template lib --vcs none
$ seal new workspace --template workspace
$ seal new kernel --template kernel --vcs none --yes
$ seal new frontend --template compiler --vcs none --yes
$ seal init --template bin
```

`new` refuses a non-empty directory. The `bin` template includes a root module
and a second file joined through `module app::util;`; the generated program
calls that module. `lib` has no `main`. `workspace` creates a root manifest and
two members with a path dependency; `crates/app` is the default member, so
`seal build` at the root selects it without `--workspace`. Every package
template writes `edition = "2026"` explicitly, and the project template writes
`language = "0.1"`. Every template writes `seal.toml`, `seal.lock`, `src/`,
`tests/`, and `.gitignore`; `--vcs git`
additionally runs `git init`. The `kernel` template is freestanding: it writes
`runtime = "none"`, `panic = "trap"`, a `kernel.ld` entry script, and a
`_start` function that exits with 42 through a generated `exit` stub. It builds
and runs on the host without libc or the Seal runtime, which is the acceptance
shape for bare-metal targets. The `compiler` template writes a small multi-file
pipeline: `src/ast.sl`, `src/parser.sl`, and `src/eval.sl` are separate modules
and `src/main.sl` imports them by absolute path. It exits with 42 and is the
worked example for module boundaries and package visibility.

## Building and checking

```console
$ seal build
$ seal build --release
$ seal build --workspace
$ seal build -p app --target x86_64-unknown-linux-gnu
$ seal build --target aarch64-unknown-linux-gnu --release
$ seal check -p app
```

`build` selects libraries, binaries, static libraries, and shared libraries and
writes them under `seal/target/<profile>/`. `check` runs the same analysis and writes no artifact.
`check --check-codegen` additionally emits LLVM code into a temporary object,
reports the code generation diagnostics, and removes the object before exiting;
nothing is linked and no project artifact is written.

`check`, `lint`, and `affected --run` share the cached `check` action. A cache
hit replays the recorded stdout, stderr, and exit status byte for byte,
including warnings, JSON output, color, remapped paths, `--max-errors`, and
denied-warning errors. Deterministic exit `0` and `1` outcomes are cached;
internal errors (`101`), panics, and the environment-dependent macro memory
guard (`E2335`) are never cached. A check miss runs in the project compiler
worker, which reuses persistent compiler sessions across commands; `--no-cache`
and `--time-passes` bypass both the cache and the worker. `-j/--jobs` runs
selected checks in parallel inside the memory budget and replays them in
selection order; `--max-errors` and `--remap-path-prefix` are forwarded to the
compiler and keyed. `--check-codegen` uses its own key. Checking writes only to
the cache, never under `seal/target/`. The automatic memory budget is a
scheduling policy and is excluded from the key; an explicit `--memory-budget`
or `SEAL_MEMORY_BUDGET` is keyed.
`-p` selects one package. Without it, every declared `default-members` is
selected; if there is no `default-members`, the root package is selected when
the root manifest has `[package]`. A workspace with several packages and no
root package or `default-members` is ambiguous (`E8005`); select with `-p` or
`--workspace`. `--workspace` selects every package, including the implicit root
package, and `--exclude <PACKAGE>` removes one by package name. Dependencies of
a selected package are still compiled inside its plan, so `-p app` builds the
library chain `app` consumes. `--all-targets` adds tests, benches, and
examples, and groups automatic integration files into the `tests` and
`benches` execution targets. A positional target name selects one target; a
positional `tests` or `benches` selects the grouped harness when one exists.

See [`workspaces.md`](workspaces.md) for the package/target decision guide and
worked multi-app layouts.
`--profile` chooses a declared profile and `--release` is shorthand for the
built-in release profile. `-g/--debug` (alias `--debug-info`) overrides the
selected profile's `debug` value, so `seal build --release -g` keeps release
optimization while embedding DWARF. `--cfg test`, `--cfg bench`, and
`--cfg debug_assertions` force the corresponding boolean condition for
coverage builds; other names are rejected because the configuration is typed.

The lockfile is refreshed before a build. `--locked` and `--frozen` compare it
with the current resolution and fail with `E8008` instead of changing it.

A target that declares `generated = ["name"]` pulls in that generator target.
`build`, `run`, `check`, `test`, and `bench` materialize the declared outputs
before planning the consumer, so no command needs a separate generator step.

A repeated build is a cache hit. Actions are keyed by their input digests,
hashed environment, and command, so changing one source rebuilds exactly the
targets that consume it. `-j/--jobs` bounds parallel actions, and the memory
budget can lower the effective count: `--memory-budget <MIB>` or
`SEAL_MEMORY_BUDGET` sets it, and without either the tool reserves a quarter
of detected available memory (cgroup-aware, with a 256 MiB floor). An explicit
`--jobs` above the budget is reduced with one warning; automatic values are
reduced silently and reported by `seal config` and `--verbose`. `--timings`
prints one line per action, and `--no-cache` bypasses reads and writes. The
status of every action is printed (`Running`, `Cached`, or a corrupt-entry
warning) unless `--quiet` or `--message-format=json` suppresses human output.
Cached frontend hits replay the captured compiler diagnostics, so warnings on
unchanged sources are not dropped. Check records use action format version 4.
See [builds.md](builds.md) for the action graph, cache layout, sandbox,
generators, native dependencies, and tasks.

## Resource limits and combined runs

Global flags `--memory-budget <MIB>` (`SEAL_MEMORY_BUDGET`), `--macro-memory
<MIB>`, and `--macro-watchdog <SECONDS>` bound memory and macro execution for
every project command. `-j/--jobs` sets the requested worker ceiling; the
effective count is the minimum of the ceiling, detected CPUs, and the memory
budget, and `seal config --key jobs-effective` or `--verbose` reports it. An
explicit `--jobs` above the budget warns once; automatic values lower silently.
Macro memory defaults to half the budget, clamped to 256 MiB through 4 GiB and
never above the budget, unless `--macro-memory` overrides it. `--no-cache`
bypasses action-cache reads and writes and the project compiler worker.
Cacheable one-shot builds, checks, tests, benchmarks, and runs route
their compiler actions through the project worker, which keeps bounded
persistent sessions keyed by plan and options so a changed input reuses the
HIR, type-check, MIR, and monomorphized results of unchanged packages and
bodies across commands. The worker exits after 15 idle minutes or when its
state directory is removed; `SEAL_WORKER=off` disables it and any worker
failure falls back to an in-process ephemeral session. `watch` keeps its
in-process persistent session.

`seal test` selects the `unit` target and grouped automatic integration target
`tests` by default; a positional file stem selects only that target, filters
match qualified names, and `--retries`, `--timeout`, `--partition`, `--stress`,
and `--no-fail-fast` keep per-test isolation with bounded 64 KiB capture. See
[testing.md](../language/testing.md) and [builds.md](builds.md). The command
benchmark fixture is in `benchmarks/command-performance/` and the repeatable
probe is `scripts/command-bench.py`.

## Cache and cleaning

```console
$ seal cache stats
$ seal cache verify
$ seal cache prune
$ seal cache prune --max-size 1073741824 --older-than 604800
$ seal cache explain <KEY>
$ seal clean
```

`cache stats` prints file counts and bytes for `objects`, `actions`, `expand`,
`query-payloads`, `tmp`, `locks`, `other`, and the `total` over the whole cache
root. `cache verify` hashes every object and validates every action record,
legacy query payload, and expansion entry. It reports corrupt paths with
`E8040` and exits `1` when something is wrong; corrupt query payloads,
obsolete payload formats, and corrupt expansion entries are discarded, while
the next build discards and rebuilds corrupt objects and action records.
`prune` applies `--older-than <SECONDS>` and the total byte budget across every
namespace, including expansion entries, legacy payloads, and stale temporary
files. Without `--max-size`, the configured budget is used; prune removes tied
objects with their actions, is idempotent, and skips content eviction while a
live build lease exists. A successful build or check automatically prunes the
cache best effort when its total exceeds the budget. `explain` prints the
action kind, display command, input paths and digests, hashed environment, and
output digests; environment values are never printed. `clean` removes
`seal/cache`, `seal/target`, and `seal/worker`; cache and worker directories
are owner-only and live caches use advisory locks and leases under
`seal/cache/locks`.

## Reproducibility

```console
$ seal verify-repro
$ seal verify-repro --keep
```

`verify-repro` copies a self-contained project into two temporary directories,
builds both, and compares every file under `seal/target` byte by byte. User
configuration under `seal/` (`targets` and pinned `toolchains`) is copied, while
the generated `seal/target`, `seal/cache`, and `seal/worker` trees are not. It
exits `1` with the first differing artifact and byte offset (`E8104`). `--keep` leaves the two trees
in place for inspection. Path dependencies outside the project root are not
copied, so the check targets self-contained projects.

Project builds pass `--remap-path-prefix <project-root>=.` to the frontend, so
debug paths do not contain the checkout directory. The same inputs therefore
produce identical bytes under different roots.

## Tasks

```console
$ seal task ci
$ seal task ci --no-fail-fast
$ seal task ci -- --verbose
```

`task` runs a `[tasks.<NAME>]` recipe without a shell. `depends-on` names other
tasks that run first, in declaration order; a cycle is rejected. Each step names
a program and an argument vector, and arguments after `--` are appended to every
step. Steps run through the sandbox with an explicit working directory,
environment, and optional timeout. A failing step stops the task unless
`--no-fail-fast` is given. The task exits `1` when any step failed (`E8046`).

## Running

```console
$ seal run
$ seal run --bin server -- --port 8080
$ seal run -p app example
```

`run` needs exactly one binary target. Tests and benchmarks are harnesses, not
programs, and never enter the default run selection; a test target therefore
cannot make a package with one binary ambiguous. A package with several
binaries is still ambiguous (`E8103`); `--bin`, or an explicit target name,
selects one. `--bin` names a target inside the selected package; when no `-p`
is given, that is the default package. Examples and generators are not default
run targets, but naming one explicitly is allowed. A target that declares
`generated` still runs its generators before the program is built. Arguments
after `--` are forwarded unchanged, and the process exit status is `seal`'s
status. `run` builds through the same action graph and cache as `build`: an
unchanged executable is a cache hit, and `--verbose` reports whether the
artifact was rebuilt or cached before the program starts.

At the workspace root with no `default-members`, `run` and `test` automatically
select the only package that has a binary or test target. They still report
`E8005` when more than one package is a candidate.

## Dependencies and registry

```console
$ seal add foo@1.2 --yes
$ seal add @scope/foo@^2 --features std --dry-run
$ seal add --git https://github.com/User/Name --yes
$ seal add --git User/Name --yes
$ seal add foo --git User/Name --rev v1.2.0 --path crates/foo --yes
$ seal remove foo --yes
$ seal update
$ seal update foo --precise foo@1.2.0
$ seal vendor --clean
$ seal audit --json
$ seal deny
$ seal sbom --output sbom.cdx.json
$ seal search serde --json
$ seal info serde
```

`add` and `remove` edit the selected package manifest with `toml_edit` and
require `--yes`; `--dry-run` prints the proposed graph without writing anything.
Both then resolve, write `seal.lock`, and run `seal check`, rolling the manifest
and lockfile back if the check fails. The global `--offline`,
`--minimal-versions`, and `--vendor` flags apply to dependency commands as well.
`update` refreshes every registry edge or only the named packages;
`--precise package@version` pins one selection and `--dry-run` leaves the
lockfile untouched.

`add --git <REPO>` is the registry-free path for a GitHub package. `<REPO>`
accepts a `https://github.com/User/Name` (or `.git`) URL or the `User/Name`
shorthand; SSH `git@github.com:User/Name.git` is accepted too. An optional
positional argument picks the import alias (`foo`) or adds a version
requirement (`foo@^1.2`); a positional `User/Name` is checked against `--git`.
Without it, the alias comes from the package name in `seal.toml` (`-` becomes
`_`). `--rev` selects a branch, tag, or commit and `--path` selects a package
subdirectory in a monorepo.

The command resolves the commit, downloads the GitHub archive over HTTPS with
bounded retries and size limits, checks the archive with the same path/link
and expansion limits as a registry package, validates the package manifest,
and installs an immutable snapshot under `deps/<owner>/<repo>/<commit>/`. The
manifest then gains a normal path dependency to that snapshot, `seal.lock` is
written, and `seal check` runs. Any failure restores the manifest and lockfile
and removes the newly created snapshot; `--dry-run` also removes it after
printing the proposal. A successful install builds offline; `GITHUB_TOKEN` or
`GH_TOKEN` authorizes private repositories, and `SEAL_GITHUB_API_URL` overrides
the REST API base for a mirror or test server. The snapshot is never fetched
again during a build; run `seal add --git` again with a new `--rev` to update
it. Git submodules and Git LFS files are not part of a GitHub archive.

`seal remove <alias> --yes` removes the dependency and, after `seal check`
succeeds, deletes the managed GitHub snapshot under `deps/` when no other
dependency uses it. `--dry-run` reports whether the snapshot would be removed
or kept. If the check or the snapshot removal fails, the manifest and lockfile
are restored.

`vendor` resolves the current graph when no lockfile exists, copies every locked
registry package into `vendor/` with checksum and tree verification, writes the
lockfile, and verifies that the new tree loads with `--offline` before
reporting success. `--clean` recreates the tree. `audit` (also available as
`deny`) checks advisories, licenses, sources, yanked versions, checksums, and
provenance; `--json` emits a report. `--require-provenance` fetches each
registry package's provenance, SBOM, API snapshot, and transparency proof and
fails when any of them is missing or invalid. `sbom` writes CycloneDX 1.5 JSON
to stdout or `-o/--output`. `search` and `info` query the signed catalog and
package indexes and support `--json`. See [dependencies.md](dependencies.md) and
[registry.md](registry.md).

## Publishing

```console
$ seal api
$ seal api --json -p app
$ seal semver-check 1.2.0
$ seal semver-check path/to/previous.api.json
$ seal publish --dry-run
$ seal publish -p app --signing-key signing.key
$ seal publish --workspace --allow-dirty
$ seal yank @scope/app@1.2.0
$ seal yank @scope/app@1.2.0 --undo
```

`api` prints the public snapshot or a summary with its digest. `semver-check`
classifies the current snapshot against a published version or a local file as
breaking, minor, or patch, prints every change, and exits `1` when a breaking
change is present (`E8091`). `publish --dry-run` validates license, readme,
sources, and signature, then prints the archive contents, size, API diff, SBOM,
and provenance without writing to the registry. A real publish refuses a dirty
Git tree (`E8095`), enforces the semver bump (`E8092`), and verifies the
registry's checksum, attestation digests, signed tree head, and inclusion proof
before reporting success. `--workspace` publishes in dependency order and skips
versions that already exist so an interrupted run can be repeated. The signing
key comes from `--signing-key`, `SEAL_SIGNING_KEY` (64 hex characters), or the
per-user `~/.config/seal/signing.key`, which is created with mode `0600` when
absent.

## Namespaces and login

```console
$ printf '%s' "$TOKEN" | seal login --token-stdin
$ seal login --registry http://127.0.0.1:8787 --allow-insecure --token-stdin
$ seal logout
$ seal owner @scope --claim --proof config
$ seal owner @scope --claim --proof dns --proof-value <TXT-VALUE>
$ seal owner @scope --add teammate
$ seal owner @scope --remove teammate
$ seal owner @scope --list
```

`login` validates the token with `GET`-equivalent `POST /api/v1/whoami` before
storing it, then writes the credentials file with mode `0600`. The token is read
from stdin with `--token-stdin` or from `SEAL_REGISTRY_TOKEN`; it is never echoed.
`logout` removes the stored token for the selected registry name. `owner` claims
or manages a namespace; a namespace that is not owned rejects publishes with
`E8083`. See [registry.md](registry.md) for the proof kinds, token scopes, and
the registry server configuration.

## Explaining the graph

```console
$ seal tree
$ seal tree -p app --features std
$ seal tree --duplicates
$ seal why -p serde --features std
$ seal why --file crates/app/src/main.sl
$ seal graph packages
$ seal graph targets --format dot
$ seal graph modules --format mermaid --focus app::root
$ seal graph actions --format json --reverse
$ seal affected --since origin/main
$ seal affected --since HEAD --run
```

`tree` prints the resolved package-instance graph. A package requested with two
different feature sets appears twice, each with its own bracketed feature list.
`--duplicates` lists packages with more than one selected version and exits
without printing the tree. `why` explains a package, feature, source file, or
target, including the dependency path from the primary package; `--json` emits a
versioned report. `why` uses `--target-triple` for cross compilation and
`--target` for the target name it explains.

`graph` prints `packages`, `targets`, `actions`, or `modules` as `ascii`
(default), `dot`, `mermaid`, or versioned `json`. `--focus` keeps a node and its
transitive descendants; `--reverse` follows edges in the opposite direction (or
reverses the whole graph when no focus is given). `affected --since REV` maps
`git diff` paths to packages and targets through the source graph and follows
reverse package dependencies; a manifest, lockfile, or toolchain change affects
the whole workspace. `--run` checks only the affected targets and `--json`
prints the report.

## Modules

```console
$ seal module list
$ seal module list -p shared --json
$ seal module show shared::math
$ seal module show root -p api --target api
$ seal module graph --format mermaid --focus shared::root
$ seal module check
$ seal module explain shared::math
$ seal module new app::billing -p shared --public
$ seal module new app::billing -p shared --public --test --dry-run
$ seal module add lib/helper.sl --module app::helper --target api --yes
$ seal module expose app::billing -p shared --yes
$ seal module move app::billing app::payments -p shared --yes
$ seal module remove app::billing -p shared --yes
```

`list` reports every local module, its files, targets, and API visibility;
`--target` restricts the report to files compiled by that target. `show` adds
imports, public items, and the modules that consume the module. `graph` prints
the module import graph in `ascii`, `dot`, `mermaid`, or JSON; `--package` and
`--target` filter it. `check` reports missing exposed modules, source files that
no target compiles, and imports that name neither a local module nor a
dependency alias. `explain` resolves a module or a dependency alias and prints
the same facts.

Creation and editing are explicit and transactional. `new` creates the file
with its `module` declaration and wires it into the selected target; generated
files never overwrite an existing path. `--public` adds the module to
`[package.api]`; `--test` creates an integration test and requires a library
target and `--public`. `add` registers an existing file, using
`target.extra-sources` when the target has an explicit source set. `expose`
changes the public API. `move` rewrites module declarations, local imports, and
the API list while preserving the file path. `remove` is the inverse of `new`:
it deletes the module's files, its source wiring, and its `[package.api]`
entries, keeps the files with `--keep-files`, and refuses to run while another
module still imports the removed one. Every mutating command accepts
`--dry-run`; `add`, `expose`, `move`, and `remove` require `--yes` before
writing. `remove` is transactional: if the edited package no longer loads or
the module wiring no longer checks, every change is rolled back.

## Documentation and API

```console
$ seal doc -p app
$ seal doc -p app --format json -o seal/target/doc
$ seal doc -p app --open
$ seal doc -p app --serve --address 127.0.0.1:8000
$ seal api -p app --json
$ seal semver-check 1.2.0 -p app
$ seal semver-check baseline-api.json -p app --json
```

`doc` renders outer `///` docs on items and fields, `/** ... */` docs, inner
`//!` module docs, signatures, `cfg` conditions, layouts, and trait/inherent
implementations. HTML goes below `seal/target/doc` by default with one page per
module and links between them; `--format json` writes `index.json` at the same
root. Private items never appear because the renderer consumes the public API
snapshot. `--open` launches the platform browser and `--serve` starts a
read-only static server; the server returns HTML, JSON, CSS, and JavaScript
with their content types. A trait's associated types and associated constants
are rendered under the trait, in declaration order, with the constant's type,
whether it has a default (`default` badge), its documentation, and its
deprecation.

The HTML site includes a per-page sidebar, breadcrumbs, grouped item sections,
an offline client-side search index, a light/dark theme toggle, responsive
navigation, permalinks, and copy buttons. Doc comments support headings,
paragraphs, ordered and unordered lists, blockquotes, horizontal rules, and
fenced code blocks; Seal blocks and item signatures receive deterministic
syntax highlighting, and every block is escaped before markup is applied. The
static output is self-contained under the output directory (`index.html`,
module pages, and `assets/`), so it can be hosted outside the project. A
generated manifest removes stale module pages on the next run.

`api` prints the same versioned snapshot the registry hashes: modules, public
items, signatures, fields, variants, `cfg`, docs, deprecation metadata,
layouts, and implementations. A deprecated item, field, or variant carries a
`deprecated` object with `since`, and optional `note` and `replacement`; the
object is absent when the declaration is not deprecated, and
`semver-check` keeps its classification unchanged.

A public trait publishes its members. `associated_types` lists the type
declarations with their bounds, and `associated_consts` lists the constant
declarations in declaration order with `name`, `ty`, `has_default`, and the
optional `docs` and `deprecated` objects. Both fields are omitted when the list
is empty, so a snapshot of a project without them has the same bytes as before
the fields existed, and the format version does not change. `semver-check`
classifies an added required constant, a removed constant, a rename, a type
change, and a removed default as breaking; it classifies an added constant with
a default and a gained default as minor. Implementations are not part of the
snapshot, so adding a constant to an implementation is not a change of the
public surface.
`semver-check` compares against a published version or a snapshot file, prints
breaking/minor/patch changes, and exits `1` for a breaking change.

## Tests and benchmarks

```console
$ seal test
$ seal test --filter parser --skip slow --exact
$ seal test --partition hash:0/4 --retries 2 --timeout 30
$ seal test --stress 5 --no-fail-fast -j 8
$ seal test --list
$ seal test --format json
$ seal test --format junit -o reports/junit.xml
$ seal bench --iterations 1000 --samples 5 --save bench-baseline.json
$ seal bench --baseline bench-baseline.json --threshold 15
```

A free function declared with `@test` or `@bench` is a harness entry point. The
legacy `test func` and `bench func` spellings remain compatibility aliases. Both
forms are configuration-aware: test functions exist in `cfg(test)` builds and
benchmark functions in `cfg(bench)` builds, so ordinary builds neither
type-check nor emit them. `assert(condition)`, `assert(condition, "message")`,
`assert_eq(left, right[, message])`, and `assert_ne(left, right[, message])`
are available inside those functions; a failed assertion panics with the source
span and the optional message. A package without a `[targets]` table
automatically gets a `unit` target that reuses the library (`reuse = "lib"`,
with access to private items), one target per `tests/*.sl` integration file, and
one per `benches/*.sl` file. Integration targets depend on the library and see
only its public API. Inferred targets carry `auto` origin; explicit manifest
targets do not, and they are never grouped. A binary-only package has no
library to reuse, so it gets no automatic `unit` target and `@test` functions
in `src/main.sl` are not discovered: put them in `tests/*.sl` or declare a
`kind = "test"` target over that source. Without a test target, `seal test`
reports `E8100`. An automatic integration file whose stem collides with an
existing target or the reserved group names `tests`/`benches` is rejected with
`E8003` instead of being skipped.

Each automatic integration file remains a separate package with its own
visibility and `cfg(test)`/`cfg(bench)` configuration, and receives a harness
label equal to its file stem. By default, all automatic integration test files
of one package are compiled into one grouped harness execution target named
`tests` (and benchmark files into `benches`): one frontend, codegen, and link
chain produces one executable per group, at
`seal/target/<profile>/tests` or `seal/target/<profile>/benches`. `seal test`
without a positional target builds the `unit` target, when present, plus one
integration group per package. `seal test foundation` still builds only that
file's target, with the same qualified names; `seal build --all-targets` and
`seal check --all-targets` group automatic integration files the same way,
while libraries, binaries, unit targets, and explicit targets stay separate.
The grouped execution target is also listed by `seal test tests` / `seal bench
benches` when it exists.

Test entry names in an integration harness are qualified as `<stem>::<module
path>::<function>` (for example `foundation::runtime_llvm_version`); unit test
names stay `module::name` (or `name` in the package root), as before. `--filter`
keeps names containing the text, so substring filters written for the old bare
integration name continue to match; `--exact` requires the whole qualified
name. `--skip` removes matching names. Reports and JUnit classnames use the
package and the `tests`/`benches` group target.

`test` builds every selected test target and runs each test in its own process,
so a panic, signal, or timeout cannot take down the runner. The package and
target are selected with the normal target/package flags, not by the test name. `--partition
INDEX/TOTAL` (and `hash:INDEX/TOTAL`) selects one CI shard. `--retries`
reruns failures, `--timeout` kills a test and its process group, and `--stress`
repeats every selected test. Fail-fast is the default; `--no-fail-fast` reports
every result. Tests run with `-j/--jobs` in parallel; the memory budget bounds
the effective worker count the same way it bounds build actions.

`--format human` prints a colored line per test and a summary. `--format json`
writes one JSON object per result plus a final `summary` event as NDJSON, and
`--format junit` writes JUnit XML (default `seal/target/test-junit.xml`, or
`-o/--output`). A failing test makes the command exit `1`. `--list` prints the
selected names and exits without running anything; it still builds or reuses
the selected harnesses, then reads the compiler's build metadata instead of
starting a `--list` process. The metadata is validated against the artifact
digest; absent, corrupt, or foreign metadata falls back to a bounded `--list`
process. `--verbose` reports how many harnesses used metadata and how many
`--list` processes started. A fallback `--list` output above 64 MiB fails with
`E8101` instead of truncating names. Test output capture keeps at most 64 KiB
per stream for failure messages and drains the rest while counting it, so a
noisy test cannot grow runner memory without bound.

`bench` uses the same metadata-first discovery and filters, runs each benchmark
body `--iterations` times per process, and reports the fastest and mean wall
time per iteration across `--samples` processes. It makes no statistical claim
beyond that measurement. `--save` writes a stable JSON baseline; `--baseline` compares
against one and exits `1` when a benchmark is slower by more than `--threshold`
percent. `--json` prints the measurements and regressions as one JSON object.

## Metadata and doctor

```console
$ seal metadata
$ seal metadata --no-deps
$ seal doctor
$ seal doctor --json --fix
```

`metadata` prints versioned, deterministic JSON containing the workspace
(`name`, `root`, members, default members, lockfile state), target triple,
packages, each package's edition and source, descriptive fields, targets
(including required features, generators, generated targets, native aliases,
`auto` origin, and whether the entry is a `group` execution target), the module
index, files, features, dependency edges with resolved names and versions, and
concrete package instances. Inferred automatic targets and the synthetic
`tests`/`benches` group targets are both listed, so an editor can show the
project model while the group target describes the default harness job. It is enough for an editor or CI job to list, select, and
navigate the workspace without running code generation. `--no-deps` keeps only
the default package.

`doctor` checks the embedded or pinned toolchain, the host target, a linker on
`PATH`, sandbox isolation, the registry configuration, the root manifest, a
writable `seal/cache` with its used bytes and configured budget, the lockfile,
and the disk used by `seal/`. A pinned
toolchain is verified against its installed tree; a missing or modified install
is `E8061`. The target check reports a declared linker, sysroot, or linker
script that does not exist, which would otherwise fail the link as `E8062`. The
sandbox check reports bubblewrap namespaces or the portable fallback, and the
registry check validates the URL and reports whether the configured token
variable is set. Manifest warnings include unknown keys and suggestions.
`--fix` creates the cache and target directories, repairs the lockfile, and
never changes source files; it never deletes data. `--json` emits the same
checks as one object with `version: 4`.

## Configuration, watch, completions, and lint

```console
$ seal config --list
$ seal config --key jobs --origin
$ seal config --json
$ seal watch --action test --filter parser
$ seal watch --once --action check
$ seal completions bash > seal.bash
$ seal completions zsh -o ~/.zfunc/_seal
$ seal completions fish
$ seal completions elvish
$ seal completions powershell
$ seal completions zsh --static -o _seal-static
$ seal man -o seal.1
$ seal lint --deny unused_import
$ seal lint --deny deprecated
$ seal lint --allow deprecated
$ seal lint --deny warnings
```

`config` resolves each key through one fixed order: command line, environment,
project manifest, user configuration, then the built-in default. The keys are
`target`, `profile`, `jobs`, `jobs-effective`, `memory-budget`,
`memory-detected`, `macro-memory`, `offline`, `registry.url`, `cache.dir`,
`cache.max-size`, `color`, `message-format`, `remote.url`, `remote.execution`,
`remote.require`, `remote.instance`, `remote.timeout`, `remote.retries`,
`remote.ca-cert`, and `remote.tls-domain`; `SEAL_TARGET`, `SEAL_PROFILE`,
`SEAL_JOBS`, `SEAL_MEMORY_BUDGET`, `SEAL_OFFLINE`, `SEAL_REGISTRY_URL`,
`SEAL_CACHE_DIR`, `SEAL_CACHE_MAX_SIZE`, `SEAL_COLOR`, `SEAL_MESSAGE_FORMAT`,
and the corresponding `SEAL_REMOTE_*`
variables supply the environment layer. `macro-memory` defaults to half the
memory budget, clamped to 256 MiB through 4 GiB and never above the budget,
unless `--macro-memory` overrides it. The bearer token is read only from `SEAL_REMOTE_TOKEN`
and is never part of resolved configuration output. The user file is
`$SEAL_CONFIG`, or `$XDG_CONFIG_HOME/seal/config.toml`, or
`~/.config/seal/config.toml`. `--origin` prints the winning layer, `--json`
prints `{key, value, origin}` objects, and `--key` narrows the output.

`watch` polls `.sl` files, `seal.toml`, and `seal.lock` and reruns `build`
(default), `check`, or `test` after the tree has been quiet for `--debounce`
milliseconds. It uses the normal action cache, so an unchanged dependency is a
cache hit. The terminal is cleared before each run when stdout is a terminal;
`--once` runs the action immediately and exits, which is the scriptable and
testable form. Polling avoids a platform-specific notification dependency and
never rebuilds in a loop. Ctrl-C clears the terminal status and exits `130`.

`completions` supports bash, zsh, fish, Elvish, and PowerShell. The default
output is a dynamic hook generated from the same clap metadata as the parser:
the shell calls the installed `seal` binary, so nested subcommands, aliases,
positional arguments, flags, value enums, and project-specific package, target,
and module names stay current without regenerating a separate command list.
For example, install zsh completions with:

```zsh
mkdir -p ~/.zfunc
seal completions zsh -o ~/.zfunc/_seal
fpath=(~/.zfunc $fpath)
autoload -Uz compinit
compinit
```

Bash can use `source <(seal completions bash)`, fish can use
`seal completions fish | source`, and PowerShell can dot-source the generated
script. Elvish uses `eval (seal completions elvish | slurp)`. `--static` emits
a standalone clap-complete script that does not call the binary; it is useful
for packaging and restricted shells, but project-specific names are then
limited to static values. `man` renders a troff page with every command and
global option. Both commands write to stdout unless `-o/--output` names a file.

`lint` applies the compiler's warning policy instead of reimplementing lint in
the CLI. The stable individual names are `unused_import` and `deprecated`;
`warnings` is the whole-warning group. `--deny` maps an individual name to the
driver's `--deny-lint`, and `warnings` to `--deny-warnings`; `--allow` maps to
`--allow-lint` and suppresses that lint. The `warnings` group cannot be allowed;
allow individual lints instead. Unknown names are `E8112`, and naming the same
lint on both sides is rejected. `--json` prints
`{status, denied_lints, allowed_lints}`. Test-only lints are checked by
`seal test`, which compiles the `cfg(test)` bodies. `lint` accepts `--jobs/-j`,
`--no-cache`, `--time-passes`, `--max-errors`, and `--remap-path-prefix` with
the same cache and replay behavior as `check`.

`sealc` accepts the same names directly through repeatable `--allow-lint` and
`--deny-lint` flags. Unknown names are a usage error (exit `2`) before any
source is read. `--deny-warnings` remains the group policy and denies warnings
that were not individually allowed or denied.

## Toolchains and targets

```console
$ seal toolchain list
$ seal toolchain checksum path/to/bundle
$ seal toolchain install --from path/to/bundle --offline
$ seal toolchain install --from path/to/bundle --public-key <HEX>
$ seal toolchain pin 0.1.0
$ seal toolchain update --offline
$ seal toolchain verify 0.1.0
$ seal toolchain which
$ seal target list
$ seal target add target.toml
$ seal target info aarch64-unknown-none --json
```

The toolchain store lives at `seal/toolchains/<version>`. Installation copies
only regular files, rejects symlinks and paths outside the bundle, verifies the
SHA-256 tree digest before and after copying, and writes the install marker only
after both checks pass. A manifest may also carry an Ed25519 `signature` over
its canonical channel, version, checksum, components, and targets; such a
bundle requires `--public-key <HEX>` and an invalid signature is `E8061`. `pin`
writes the same manifest to `seal-toolchain.toml`;
`update` selects the highest installed semantic version. Both are offline by
default. A bundle's metadata names `channel`, `version`, `checksum`,
`components`, and `targets`; use `seal toolchain checksum` when authoring one.

`seal target list` always includes the host and adds every
`seal/targets/*.toml`. `add` validates and installs a specification under the
triple in the file; `info` prints the resolved TOML or a stable JSON object.
Target specifications are documented in [manifest.md](manifest.md#targets).

## Output policy

Status lines go to stdout and artifact paths are indented below them. `--quiet`
suppresses status without suppressing JSON from `metadata`, `doctor --json`, or
a program run. `--message-format=json` also suppresses human status so stdout
stays machine-readable.

Color is automatic only when stdout is a terminal. `NO_COLOR` and `--color
never` disable it; `--color always` keeps ANSI output even when redirected.
Errors and warnings always go to stderr.

## Driver integration

`seal` writes a `CompilePlan` JSON file and calls the driver. The low-level
equivalent is:

```console
$ sealc check --plan-file plan.json
$ sealc build --plan-file plan.json
$ sealc build --emit=api plan.json -o api.json
$ sealc build --emit=obj plan.json -o module.o
$ sealc build --emit=staticlib math.sl -o libmath.a
$ sealc build --emit=cdylib math.sl -o libmath.so
```

A plan names the target, profile, packages in dependency order, source files,
each package's edition, exposed modules, dependency aliases, cfg values, the
entry function, and the artifact path. Invalid JSON or an unknown schema is
`E8001`; a graph that violates the plan invariants is `E8010`. Neither can
panic the driver. Plan version 4 adds the optional per-package `harness` label
used by grouped and explicit integration harnesses; version 3 plans load with
no label, version 2 plans are upgraded to edition `2026` in memory, and
version 1 plans keep `stdlib = "none"`. The historical `sealc build file.sl` path is unchanged;
there, `--edition YEAR` selects the edition, and `--language-version
MAJOR.MINOR` selects the language version.

`--emit=api` writes a JSON snapshot of the package modules and public items
instead of code. It is a tool-facing snapshot, not a stable ABI.
`--emit=staticlib` and `--emit=cdylib` produce C libraries; the C surface is
the set of `export "c"` functions. Without `-o`, their default names are
`lib<input>.a`/`.lib` and `lib<input>.so`/`.dylib`/`<input>.dll`.

## Exit status

`0` means success. `1` is a project or compilation error, `2` is a usage error,
and `101` is an internal compiler error. `seal run` returns the child's status.
