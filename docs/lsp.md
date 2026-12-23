# Seal language server

`seal-lsp` is the editor protocol front end for the Seal compiler and IDE. It
owns stdin/stdout framing, document synchronization, request scheduling, worker
coordination, and protocol conversion. Compiler and IDE crates never see JSON-RPC
types; they return plain values and receive one shared request context.

## Process and lifecycle

`seal-lsp --stdio` is the only transport. `--log-file` redirects logs, and
`--metrics-trace` logs bounded per-request stage traces at debug level.
`--threads <n>` sets the analysis workers; the default is one fewer than the
available cores, clamped to `2..=8`.

Startup accepts `initialize`, advertises capabilities, and loads workspace roots
asynchronously. Document overlays override disk text. `shutdown` cancels
in-flight work, stops the checker supervisor, coalesces pending notifications,
flushes the writer, and then exits cleanly on `exit`. A broken frame, reader
failure, writer failure, or failed shutdown exits with a non-zero status.

Workspace reloads use a generation counter. A load that finishes after a newer
generation was requested is discarded and counted as stale. Checker runs have
their own generation and are supervised by an actor; a timeout or shutdown kills
the child process tree and reports a status error without blocking the main
loop.

## Freshness and error codes

Every request is gated against the document stamp and analysis revision that it
observed. The precedence is client cancel, then stale edit or view change, then
deadline. Client errors are stable:

| Outcome | Code | Meaning |
|---|---:|---|
| Cancelled by client | `-32800` `REQUEST_CANCELLED` | `$/cancelRequest`, shutdown, or closed view |
| Stale snapshot | `-32801` `CONTENT_MODIFIED` | Snapshot changed; retry against the new revision |
| Cancelled by server | `-32802` `SERVER_CANCELLED` | Feature deadline expired or server policy |
| Feature failure | `-32803` `REQUEST_FAILED` | The feature cannot answer |
| Busy | `-32001` `SERVER_BUSY` | Priority lane is full or ingress is overloaded |
| Not initialized | `-32002` `SERVER_NOT_INITIALIZED` | Request arrived before `initialize` |

A stale request is retried once when it is still active and not cancelled. A
second stale result returns `CONTENT_MODIFIED`. Late worker results whose id is
no longer in flight are dropped and counted; a response id is answered exactly
once. Cancelling an unknown or already answered id is ignored.

## Document synchronization and recovery

All untrusted document input is validated at the boundary with the limits in
[`crates/lsp/src/limits.rs`](../crates/lsp/src/limits.rs):

| Limit | Value |
|---|---:|
| Single document or source file | 16 MiB |
| Open documents | 512 |
| Total open overlay bytes | 128 MiB |
| Content changes per notification | 4,096 |
| Change bytes per notification | 16 MiB |
| Per-change accounting overhead | 64 bytes |
| JSON-RPC message body | 32 MiB |
| JSON-RPC header block | 8 KiB |

Invalid ranges, stale versions, over-limit documents, and malformed changes are
rejected without corrupting the stored state. A rejected notification produces
a document warning or failure counter. A desynchronized overlay is marked
explicitly and recovers on a full-document replacement; the server never
pretends to be synchronized.

Pull diagnostics are versioned with a result id. An unchanged report returns
`Unchanged` for the same digest. Push and pull publication coalesce pending
work and drop obsolete results. A pull-only client never runs the workspace
header pass: opening a document does not start a background pass whose results
would never be published.

Each test or benchmark target has its own analysis view. The base view always
stays materialized. At most one non-base view stays materialized at a time:
the server evicts the least recently used idle target view before building a
new one, and a later request rematerializes the view from the current VFS
snapshot. This keeps memory bounded by one target instead of growing with the
number of open test files. Releasing a view returns its freed memory to the
operating system through the `mimalloc` global allocator used by `seal-lsp`.
A pull-diagnostics request that must materialize a cold target view gets a
20 s soft deadline; a request on a warm view keeps the 5 s budget.

## Budgets and truncation

Features convert and serialize off the dispatcher. Responses apply item and
byte budgets before full materialization and append one deterministic
truncation marker when the cap is reached. Budgeted paths cover hover,
diagnostics, completion, signature help, code actions, semantic tokens,
document symbols, folding ranges, selection ranges, and expansion lenses.
Serialization stays bounded by the same client capabilities and budgets.

## Cancellation and deadlines

`seal-cancel` defines the cancellation token shared by every stage. The token
carries client-cancel, stale, deadline, and shutdown signals. Compiler and IDE
loops check it at bounded item and byte intervals: lexer, parser, macro host,
HIR lowering, type checking, semantic fact collection, IDE feature loops, and
protocol conversion/serialization. Cancelled computations never store a partial
result in a cache or Salsa memo.

Deadlines use soft and hard budgets. The soft budget matches the feature budget;
the hard budget is `min(5 * soft, 120 s)`. Crossed deadlines return
`SERVER_CANCELLED`, are counted as deadline expirations, and do not populate
caches. Background diagnostics reschedule instead of failing. The dispatcher
drops late outcomes after cancel, edit, or shutdown and always answers the
tracked request id exactly once.

Writes cancel outstanding Salsa snapshots through the same path. Conflict
precedence is: client cancel (`-32800`) beats stale (`-32801`) beats deadline
(`-32802`).

## Queues, priority, and overflow

Ingress has separate lanes for lifecycle and latency-sensitive work, normal
requests, and background work. `$/cancelRequest`, `shutdown`, and `exit` use the
latency lane; requests use the normal lane; diagnostics and background work use
the background lane. Byte and message accounting is bounded at every queue and
at the outbound writer.

A full ingress lane rejects new work with `SERVER_BUSY` while keeping already
queued tasks. A dropped synchronization notification marks the affected
document desynchronized and triggers a safe recovery path. When the client
stops reading, the writer applies bounded backpressure and shutdown closes the
pipe instead of blocking forever. Outbound publication coalesces replaceable
notifications; response payloads remain bounded by budgets.

## Checker supervision and process trees

Checker runs execute through `CheckerSupervisor` as an actor with bounded
stdout/stderr capture (16 MiB stdout, 64 KiB stderr retained for status).
Collector threads join with bounded timeouts. Timeout and shutdown kill the
child process tree rather than only the direct child: process groups on Unix,
and `taskkill /T /F` with a direct-child fallback on Windows. Spawn failure,
timeout, output overflow, and tree-kill failure are reported through status and
logs; the server stays responsive.

## Metrics and status schema

`seal/session/status` returns a stable JSON object. Top-level fields are
`server`, `version`, `encoding`, `pullDiagnostics`, `refreshSupport`, `revision`,
`files`, `projectPackages`, `projectFiles`, `primaryPackage`, `primaryFiles`,
`openDocuments`, `uptimeMs`, `documents`, `roots`, `pendingDiagnostics`,
`publishedFiles`, `sweepRemaining`, `views`, `loader`, `diagnostics`, `checker`,
`diagnosticFailures`, `bodyQueries`, `bodyDiagnostics`, `semanticTokens`,
`folding`, `selection`, `completion`, `hover`, `signatureHelp`, `inlayHints`,
`semanticCache`, `queues` (ingress and outgoing lanes), `background`,
`metrics`, and `cancellation`.

`metrics` exposes bounded fixed buckets and counters with no per-request
allocation or lock on hot paths:

- `stages`: `sync`, `snapshot`, `parse`, `header`, `body`, `lowering`,
  `feature`, `conversion`, `serialization`, `queueWait`, `lockWait`, `checker`,
  `cancelObservation` with `count`, `totalUs`, `maxUs`, `meanUs`.
- `counters`: `cancelledRequests`, `staleResults`, `droppedResults`,
  `deadlineExpirations`, `serverCancelled`, `busyResponses`, `cacheHits`,
  `cacheMisses`, `duplicateBuilds`, `coalescedNotifications`,
  `droppedNotifications`, `preparationFailures`, `syncFailures`,
  `transportFailures`, and truncation counters per feature.
- `histograms`: fixed 12-bucket histograms for `queueWait`, `lockWait`, and
  `cancelObservation`, each with `count`, `p95Ns`, `maxNs`, and `buckets`.
- `gauges`: `activeTasks`, `queueNormal`, `queueBackground`, `queueLatency`,
  ingress/outgoing message and byte depths, `pendingDiagnostics`,
  `publishedFiles`.
- `cancellation`: the cancellation counters plus `queueWait`, `lockWait`, and
  `cancelObservation` histogram summaries.
- `rssKiB`: current process resident memory.

`traceEnabled` reports whether `--metrics-trace` is active. Health diagnostics
are also visible in `documents` (warnings, failures, ignored updates, stale
versions, desync transitions, rejected transitions), `loader` (errors, warnings,
stale/failed loads), `checker` (last error and duration), `diagnostics`, and
`cancellation`/`counters` for dropped results and transport failures.

## Benchmarks and regression lanes

`seal-lsp-bench` emits one JSONL sample per run and one summary per scenario and
mode. It supports 21 scenarios from `cold-initialize` through
`thread-process-rss`, in `inproc`, `stdio`, or `both` mode. `--deterministic`
forces one sample and one worker thread for repeatable shape.

Two lanes are defined by `scripts/lsp-bench-lanes.sh`:

- `smoke` runs the deterministic functional suite: bench unit tests plus
  `cold-initialize`, `warm-hover`, `warm-completion`, `save-batch-100`,
  `invalid-sync`, and `cancellation-storm` over stdio. It fails if a request is
  unanswered, a cancellation is not observed, or a smoke threshold is exceeded.
- `perf` runs all scenarios with `--samples 3` (or `SEAL_LSP_BENCH_SAMPLES`) in
  both modes and checks p95 ceilings, cancellation observation p95, RSS, and
  protocol invariants against `scripts/lsp-bench-thresholds.json`.

Thresholds are keyed by `Linux-x86_64-<rustc-version>` and fall back to
`default`. Set `SEAL_LSP_BENCH_KEY` to record a machine-specific entry. Run:

```text
scripts/lsp-bench-lanes.sh smoke
scripts/lsp-bench-lanes.sh perf
```

`smoke` is suitable for CI every change. `perf` is a release or nightly lane on
a quiet machine; record the toolchain, CPU, run command, log path, and p95/RSS
values with any budget change. Existing IDE perf budgets remain in
`crates/ide/tests/*_perf.rs` (`#[ignore]`, release).

## Growth path

New features register through the shared request context: freshness stamp,
cancellation token with soft/hard deadline, conversion budget, and prepared
outcome serialization. Adding a feature must not add dispatcher-side analysis,
unbounded channels, late caps, or new cancellation plumbing. New metrics use the
fixed enum lists in `seal-metrics` so the status schema stays stable without
per-request allocation.
