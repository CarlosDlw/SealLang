# Builds, the action cache, and hermetic tools

`seal build` is an action graph, not a sequence of compiler calls. Each action
has a content key; a repeated build with the same key reads the recorded result
from the local cache instead of running the command again.

```
check       compile plan + inputs + diagnostic options -> exit code, stdout, stderr
frontend    one compile plan -> .sealmono (per-CGU LLVM bitcode) + link metadata
codegen-cgu one bitcode unit -> one native object
link        objects + runtime + native libraries -> executable, staticlib, or cdylib
generate    generator executable + inputs -> declared files
native      pkg-config or explicit flags -> a cached probe result
```

Automatic integration test files (`tests/*.sl`) and benchmark files
(`benches/*.sl`) of one package are grouped by default into one compile plan
and one harness target named `tests` or `benches`. The plan keeps one package
per file, each with its own visibility, `cfg(test)`/`cfg(bench)` configuration,
and `harness` label, plus the shared library dependency; one frontend, codegen,
and link chain produces the group executable at `seal/target/<profile>/tests` or
`benches`. Explicit targets are never grouped. Each package in a grouped harness keeps its
own monomorphization, vtable, and drop-glue limit, so grouping valid integration
files cannot make their combined instances exceed the single-package budget.
Compile-plan schema version 4 carries the optional `harness` label, includes it
in the frontend and check keys, and version 2 and 3 plans load with no label.

The frontend runs analysis and monomorphization once and partitions the
resulting LLVM module with `llvm-split --round-robin`. Each `codegen-cgu` action
reads only its unit and runs that unit's optimization pipeline, so it never
lowers a type, MIR body, or generic instance again. Optimization is per unit,
not in the frontend: the expensive passes are what the split parallelizes.
Code generation units run in parallel and are cached independently: editing one
function invalidates the frontend and the unit that contains that function,
while the other units and the link remain cache hits when the object bytes do
not change.

## Where state lives

| Path | Contents |
|------|----------|
| `seal/target/<profile>/` | Materialized artifacts selected by targets |
| `seal/cache/objects/` | blake3-addressed bytes, sharded by the first two hex digits |
| `seal/cache/actions/` | One JSON record per action key |
| `seal/cache/locks/` | Advisory locks and live build leases |
| `seal/cache/tmp/` | Temporary work directories and staging files |
| `seal/cache/expand/` | One file per macro invocation the front end already ran |
| `seal/cache/query-payloads/` | Legacy duplicate payloads; ignored by builds and removed by prune or verify |
| `seal/worker/<key>/` | Compiler worker state (`server.json`, owner-only `0600`, key directory `0700`) |
| `seal/toolchains/<version>/` | Installed, checksum-verified toolchain bundles |

Cache directories are owner-only (`0700`) and objects are `0600`. Objects,
`.sealmono` archives, and materialized outputs stream through 64 KiB buffers in
both directions, so the cache never reads a whole archive or object into
memory. Objects are written to a unique temporary file, flushed, and renamed
into place, so a reader never observes a partial object. Two concurrent builds
may write the same object; both bytes are content-addressed, so keeping either
is correct. The action record plus CAS objects are the single authoritative
cache for frontend archives and metadata; there is no second copy under
`query-payloads`.

A build holds an activity lease under `seal/cache/locks/` while it uses the
cache. Lease acquisition and pruning share one advisory control lock, so a
prune never removes an object an in-flight action needs: when a live lease
exists, prune cleans dead locks and stale temporary files but skips content
eviction. Locks owned by live processes are never removed. Every command
removes dead-process temporary directories and locks at startup; live work
directories are preserved even when old, and temporary files are removed on
success, failure, and cancellation through an RAII guard.

## Remote cache and execution

The local cache is always authoritative and the build never requires a network.
A REAPI v2 endpoint is opt-in through flags, `SEAL_REMOTE_*` environment
variables, or the `remote` table in the user configuration. Command-line values
win over environment values, then user configuration, then defaults.

| Setting | Flag | Environment |
|---------|------|-------------|
| Endpoint URL | `--remote <URL>` | `SEAL_REMOTE_URL` |
| Remote execution | `--remote-execution` | `SEAL_REMOTE_EXECUTION` |
| Strict mode | `--require-remote` | `SEAL_REMOTE_REQUIRE` |
| Instance | `--remote-instance <NAME>` | `SEAL_REMOTE_INSTANCE` |
| Request timeout | `--remote-timeout <SECONDS>` | `SEAL_REMOTE_TIMEOUT` |
| Retry limit | `--remote-retries <N>` | `SEAL_REMOTE_RETRIES` |
| CA bundle | `--remote-ca-cert <PATH>` | `SEAL_REMOTE_CA_CERT` |
| TLS server name | `--remote-tls-domain <NAME>` | `SEAL_REMOTE_TLS_DOMAIN` |
| Bearer token | none | `SEAL_REMOTE_TOKEN` |

The token is accepted only from the environment. It is sent only in the
gRPC `authorization` header, never placed in a command, action, input tree,
record, or log, and `Debug` output for the token and endpoint configuration is
redacted. HTTPS uses the host root store unless `--remote-ca-cert` names a
bundle; certificate verification cannot be disabled.

A lookup hashes the local action key into a canonical REAPI `Action` whose
`salt` is that key and whose `Command` commits the action kind, sorted input
paths and digests, hashed environment, display command, and expected outputs. A
remote hit downloads every declared output, verifies its digest and size, and
writes it to the local CAS before the action is considered cached. A miss runs
the action and uploads the successful record. Small objects use bounded
`BatchUpdateBlobs`/`BatchReadBlobs` calls with Zstandard when the server
advertises it and the compressed form is smaller; larger objects use ByteStream
in 64 KiB identity chunks.

With `--remote-execution`, the frontend and `codegen-cgu` actions run on the
worker instead of locally. The client uploads a canonical `Directory` tree,
`Command`, and `Action`, consumes `Execute`/`WaitExecution`, checks the returned
files, stdout, stderr, and exit status, and only then records the result. Link,
generator, and native-probe actions stay local because they consume host
toolchains, native libraries, or package files outside their declared inputs.
Platform properties (`os`, `arch`, `tool`) travel with every action and are
checked by the worker before it runs anything.

Network, authentication, capability, and timeout failures produce a warning and
disable remote access for the rest of the build, which continues from the local
cache. A remote action that ran and failed is never retried locally: compiler
errors are reported as remote failures. `--require-remote` turns any remote
failure into a build failure instead of falling back. `--offline` together with
any configured endpoint is `E8128`, and strict modes without an endpoint are
`E8129`.

## Running a reference endpoint

`seal-remote-server` is an in-process and self-hosted REAPI v2 endpoint for
tests and small deployments. It stores verified blobs and action results under
`--root`, uses owner-only files and atomic renames, survives restarts, requires
a token unless `--allow-anonymous` is explicit, and can serve TLS with
`--tls-cert`/`--tls-key`.

```console
$ SEAL_REMOTE_TOKEN=... seal-remote-server \
    --root /var/lib/seal-remote \
    --listen 127.0.0.1:8980 \
    --tool-path /opt/seal/bin
$ SEAL_REMOTE_TOKEN=... seal build \
    --remote https://cache.example:8980 \
    --remote-execution --require-remote
```

The worker resolves `sealc` through `--tool-path` or `PATH`, materializes inputs
into a fresh private work directory, runs the sandbox with no network and an
empty environment plus declared variables, and rejects missing, directory,
symlink, or escaping outputs. A relative program containing a slash must stay
inside the work tree, and an absolute program is accepted only below
`--tool-path`. Directories, symlink outputs, and multi-tenant scheduling are
outside the reference endpoint's contract; the client reports unsupported
capabilities as `E8126` rather than silently degrading a result.

## Action keys

An action key is the blake3 digest of a canonical JSON description containing:

- the action kind;
- every input file, sorted by project-relative path, with its content digest;
- the environment, as a map from name to the digest of the value;
- the display command;
- the keys of its dependencies.

Environment values are never stored as plaintext, in the record, in logs, or in
`--verbose` output. `seal cache explain <KEY>` prints the names and digests, the
command, and every output digest.

The frontend key includes the normalized compile plan: target, profile, package
instances, cfg values, entry, and every source file digest, plus the
diagnostic presentation settings and captured stdout/stderr outputs. Cached
frontend hits replay warnings instead of dropping them.

The `check` key includes the normalized compile plan without its output path,
every source and standard-library input digest, the compiler and toolchain
identity, and every diagnostic or acceptance option: lints, deny-warnings,
max-errors, error format, color, remap prefixes, `--check-codegen`, and
`--time-passes`. `--time-passes` and `--timings` bypass cache reads and writes,
as does `--no-cache`. Deterministic exit `0` and `1` results are stored as
exit-code/stdout/stderr outputs; exit `101`, panics, and environment-dependent
`E2335` macro memory refusals are never cached. An explicit memory budget is
keyed, while the automatically detected budget is a scheduling policy and is
excluded so machine load changes do not invalidate check keys. Action record
format version 4 identifies the authoritative CAS cache and invalidates earlier
records.

A `codegen-cgu` key
uses the digest of its own split unit and a digest of the target/entry/profile,
not the whole archive, so unrelated units keep their cache entries while a
changed optimization level invalidates all of them. The link key includes every
object digest, the link metadata digest, every native result, the linker
arguments, and the link kind, so an executable, static library, and shared
library never share a cache entry. It also includes the resolved target
specification, runtime and panic policy, linker, linker script, sysroot,
toolchain version, `SOURCE_DATE_EPOCH`, and reproducibility flag. Changing
`--target`, a target TOML file, a profile, or a pinned toolchain therefore
invalidates exactly the actions whose bytes depend on it.

A project can pin a toolchain with `seal-toolchain.toml`. Before planning, the
CLI verifies the installed tree against the pinned SHA-256 digest and checks the
version and declared targets; a missing or modified install is `E8061`. Bundles
are installed offline with `seal toolchain install --from <DIR>`; no download is
attempted without a verified checksum.

## Compiler worker and incremental sessions

Cached actions cover unchanged inputs. When one input changes, the affected
action runs again, and the compiler still has to descend through the plan's
packages, types, and bodies. A one-shot command keeps its compiler session only
for one process, so it would forget every query when the command exits. The
project worker keeps those sessions alive between commands.

`build`, `check`, `run`, `test`, `bench`, and the language server's `check`
on-save route cacheable compiler actions through a worker process for the
project. The worker runs the driver with persistent sessions keyed by the
normalized plan (without its output path) and the tracked compiler options. An
edit to one source keeps the HIR declaration fingerprint, type-check result,
MIR body, and monomorphized instance of every unchanged package and body, so a
later command recomputes only what changed. The action cache stays the first
layer: an unchanged target or check never reaches the worker.

The worker is started on demand from the current `seal` executable and is
per-project: its state lives under `seal/worker/<key>/server.json`. The key
hashes the executable identity, working directory, protocol version, and every
`SEAL_*` variable plus the compiler-relevant environment (`PATH`, `CC`, `AR`,
`SOURCE_DATE_EPOCH`, `HOME`, `RUST_MIN_STACK`, `XDG_CACHE_HOME`,
`XDG_CONFIG_HOME`). A different binary, environment, or project never shares a
worker. The server listens only on `127.0.0.1` with an ephemeral port, stores
its token in an owner-only file, and rejects requests without the token. It
exits when it stays idle for 15 minutes (`SEAL_WORKER_IDLE_SECS` overrides the
timeout) or when its state directory is removed (for example by `seal clean`).
In-flight requests finish before exit. The session cache is bounded by 16
sessions, 512 MiB of estimated retained state, and 128 source generations per
unit.

Any worker error (missing executable, refused connection, protocol failure,
stale state, disabled worker) falls back to an in-process invocation, so a
worker is never required for correctness. `SEAL_WORKER=0`, `off`, `false`, or
`no` disables it; `--no-cache`, `--time-passes`, timing-only runs, and `watch`
use an in-process session instead. `watch` already keeps one persistent session
in its own process for the loop, while one-shot commands get the same reuse
through the worker.

## Cache behavior

A lookup verifies that every output object still exists and hashes to its key.
A malformed record, a missing output, or a corrupt object is a miss: the record
is removed, the action runs again, and the corrupt object is replaced. A build
therefore repairs its own cache instead of failing forever on one bad byte.

```console
$ seal build              # run actions and record results
$ seal build --no-cache   # bypass cache reads and writes
$ seal build --timings    # one line per action
$ seal build -j 8         # at most eight actions at once
$ seal cache stats        # counts and bytes for every namespace and the total
$ seal cache verify       # hash objects and verify actions, payloads, and expansions
$ seal cache prune        # enforce the configured total budget
$ seal cache prune --max-size 1073741824 --older-than 604800
$ seal cache explain <KEY>
$ seal clean              # remove seal/cache, seal/target, and seal/worker
$ seal verify-repro       # build two copies and compare every artifact
```

`cache stats` reports `objects`, `actions`, `expand`, `query-payloads`, `tmp`,
`locks`, `other`, and the `total` across the whole cache root. `cache verify`
hashes every object, validates every action record, and verifies legacy query
payloads and expansion entries. Corrupt query payloads, obsolete payload
formats, and corrupt expansion entries are discarded with an `E8040` warning;
verification reports corrupt objects and action records without deleting them,
and exits `1`. The next build discards a corrupt record or object and rebuilds
it.

`cache prune` applies to every namespace. `--older-than <SECONDS>` removes
entries of at least that age from objects, actions, expansion entries, legacy
query payloads, unclassified files, and stale temporary files; `--max-size
<BYTES>` enforces a total byte budget over the whole cache root. Without
`--max-size`, prune uses the configured budget: `[cache] max-size` in the root
`seal.toml`, or `SEAL_CACHE_MAX_SIZE`, or `cache-max-size` in the user
configuration, or the 4 GiB default, in that order. Action records are removed
with their unreferenced objects, so pruning never leaves an action pointing at
missing bytes. Prune is idempotent and reports removed entries and reclaimed
bytes; it skips content eviction while another build holds a lease.

A successful `seal build` or a `seal check` whose targets all exit `0` runs a
best-effort automatic prune when the cache exceeds its budget. Prune failures
never fail the command. `seal check`, `seal lint`, and `seal affected --run`
replay check records without writing under `seal/target/`; `seal check
--check-codegen` has a distinct key.

The number of jobs never changes the bytes of an artifact: independent actions
run in parallel, but each action's output is a pure function of its key.
`codegen-cgu` actions for one target also run in parallel. Frontend actions for
different targets run in parallel too within the frontend resource class:
LLVM target registration is initialized once per process, and every compilation
owns its own context, module, and target machine. The ready-queue scheduler
dispatches actions only when a slot is available under the per-class limits,
the `--jobs` ceiling, and the memory budget, so it never starts a worker that
just waits on a lock. A failed action stops new work; already-running workers
are joined and their temporary directories are removed.

`seal verify-repro` copies a self-contained project into two temporary
directories, builds both, and compares every file below `seal/target`. Project
builds pass `--remap-path-prefix <root>=.` to the frontend, so debug paths do
not embed the checkout location. Reproducible links receive
`SOURCE_DATE_EPOCH` (default `0`, or the environment value) and omit a
nondeterministic build ID on GNU targets. Static archives are written with
sorted members and normalized metadata. `seal build` itself is deterministic
for the same toolchain, target, features, and environment; the command makes
that contract testable, including freestanding outputs.

### Measuring the split

`cargo run --release -p seal-build --example cgu_bench` builds a synthetic
project with one, two, and four CGUs. It reports the median clean build, the
median incremental build after editing one function, the number of actions
that missed the cache, whether repeated clean builds are byte-identical, and
whether every binary exits with the same status. `SEAL_BENCH_FUNCTIONS`
changes the workload (default 800).

The numbers are host-dependent. On the 4-CPU reference host with 800 functions
and `stdlib = "none"`, the measured medians were: 1 CGU clean 343 ms and one
edit 331 ms; 2 CGUs clean 524 ms and one edit 532 ms; 4 CGUs clean 537 ms and
one edit 520 ms. `llvm-split` runs serially in the frontend and each
`codegen-cgu` starts a process, so extra units did not speed up this workload.
Develop builds therefore keep `codegen-units = 1` as the default; a profile
`codegen-units` value remains the explicit override for workloads where the
trade-off differs. Repeated clean builds with each unit count were
byte-identical, and the incremental cache contract holds: an edit reruns the
frontend, the affected unit, and the link.

## Sandbox

External commands run through `seal-sandbox`. On Linux the backend uses
bubblewrap:

- an empty mount namespace exposes only the host toolchain directories and the
  paths named by the policy;
- inputs are read-only bind mounts, output directories are writable;
- `--unshare-all` removes the network unless the policy allows it;
- `--die-with-parent` and `--new-session` prevent an orphaned tool from
  surviving the build;
- the environment starts empty, so `HOME`, tokens, and locale settings never
  leak.

A wall-clock timeout kills the process and reports `E8044`. On a host without
bubblewrap, a policy may allow the portable fallback, which keeps the timeout
and empty-environment contract but cannot hide host files. The reported
isolation (`namespaces` or `portable`) is never silently upgraded.

## Generators

A generator is a host executable target that writes source files:

```toml
[targets.table]
kind = "generator"
entry = "root::main"
sources = ["src/table.sl"]
inputs = ["data/*.txt"]
outputs = ["generated/table.sl"]

[targets.app]
kind = "bin"
entry = "root::main"
sources = ["src/main.sl"]
generated = ["table"]
```

A target lists the generators whose outputs it compiles. Target selection adds
those generators transitively, so a plain `seal build`, `run`, `check`, `test`,
or `bench` runs them before planning the consumer. The build stores each output
in the cache, exposes the files it materialized to callers, and adds them to the
consumer's compile plan and action key. Generated files are never allowed to
overwrite a real source file.

Outputs are a contract:

- every declared output must exist after the command succeeds, or the build is
  `E8042`;
- every file below a declared output directory must match an output glob, or it
  is an undeclared output (`E8042`);
- an output that collides with a source, or with another generator, is
  `E8042`/`E8047` before the generator runs;
- changing a declared input or the generator executable changes the action key,
  so the generator reruns and the consumer is recompiled.

The generator receives `SEAL_GENERATOR_INPUTS`, `SEAL_GENERATOR_OUTPUTS`, and
`SEAL_GENERATOR_TARGET`. It runs in a staging tree that mirrors the package
layout: declared inputs and the executable are read-only mounts, output
directories are writable, and nothing else from the package is visible. Output
paths in `SEAL_GENERATOR_OUTPUTS` are absolute paths inside that staging tree.
After validation the build materializes the accepted files into the package and
stores them in the CAS; the staging tree is removed.

## Native dependencies

Native libraries are declared, never probed silently:

```toml
[native.math]
libs = ["m"]

[native.zlib]
pkg-config = "zlib"
static = true

[targets.app]
kind = "bin"
entry = "root::main"
native = ["math", "zlib"]
```

An explicit declaration contributes its `libs` and `search-paths`. A
`pkg-config` declaration runs `pkg-config --libs [--static] <name>` in the
sandbox and parses `-l`, `-L`, `-pthread`, and `-Wl,` flags. A missing package,
a missing pkg-config, or an unsupported flag is `E8043`. The result is cached
with the pkg-config executable digest, the declaration, and
`PKG_CONFIG_PATH`; it is also written to `seal.lock` after a successful build so
`--locked` covers native resolution. A changed result with `--locked` is
`E8008`.

## Tasks

Tasks are declarative steps without a shell:

```toml
[tasks.ci]
description = "check and build"
steps = [
  { program = "seal", args = ["check"] },
  { program = "seal", args = ["build", "--release"], timeout = 600 },
]

[tasks.release]
steps = [
  { program = "seal", args = ["build", "--release"], env = { SEAL_LOG = "info" } },
]
```

```console
$ seal task ci
$ seal task ci --no-fail-fast
```

Steps run in order through the sandbox with the project root writable, an empty
environment plus the declared values, an optional `cwd` relative to the project,
and an optional timeout. A failing step stops the task unless
`--no-fail-fast` is given; the task exit status is `1` when any step failed.
There is no implicit shell, so `>` and `&&` are arguments unless the program is
a shell the task explicitly names.

## Diagnostics

| Code | Meaning |
|------|---------|
| `E8040` | Cache object or action record invalid |
| `E8041` | Sandbox policy or input violation |
| `E8042` | Generator output contract violated |
| `E8043` | Native dependency not resolved |
| `E8044` | Sandbox timeout |
| `E8045` | Build action or graph failure |
| `E8046` | Task failure |
| `E8047` | Two build outputs claim one path |
| `E8070` | Invalid `.sealmono` metadata |
| `E8104` | Reproducibility comparison failed |

## Current scope

The frontend emits a `.sealmono` archive with one LLVM bitcode unit per CGU;
`sealc codegen --mono ... --cgu N` turns one unit into one object, and the link
action joins every object with the runtime and native libraries. The archive is
validated (magic, version, count, sizes, and blake3 digests) before LLVM runs;
invalid metadata is `E8070`. The split requires the `llvm-split` tool from the
same LLVM installation as the compiler; `SEAL_LLVM_SPLIT` selects another path.

`sealc build file.sl` keeps the all-in-one path and does not use the CAS or the
sandbox. `export "c"` functions and `staticlib`/`cdylib` targets are part of the
current surface: the link action produces `lib<name>.a`/`lib<name>.lib`,
`lib<name>.so`, `lib<name>.dylib`, or `<name>.dll`, and a library target has no entry function.
A static archive is deterministic and contains the runtime; a shared library is
linked from the same objects with the platform's shared flag. Only declared
exports enter the dynamic symbol table. `seal verify-repro` compares both kinds
byte by byte; see [language/ffi.md](../language/ffi.md#8-exporting-seal-functions-to-c).
