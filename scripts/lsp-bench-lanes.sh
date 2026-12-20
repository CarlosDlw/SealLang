#!/usr/bin/env bash
# Runs the deterministic smoke lane or the release performance lane for seal-lsp.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

LANE="${1:-smoke}"
KEY="${SEAL_LSP_BENCH_KEY:-$(uname -s)-$(uname -m)-$(rustc -V | awk '{print $2}')}"
BENCH="$ROOT/target/release/seal-lsp-bench"
SERVER="$ROOT/target/release/seal-lsp"
THRESHOLDS="$ROOT/scripts/lsp-bench-thresholds.json"
OUT_DIR="${SEAL_LSP_BENCH_OUT:-$ROOT/target/lsp-bench}"
mkdir -p "$OUT_DIR"

cargo build --release -p seal-lsp -p seal-lsp-bench
cargo test --release -p seal-lsp-bench --lib

case "$LANE" in
  smoke)
    OUT="$OUT_DIR/smoke.jsonl"
    : > "$OUT"
    for scenario in cold-initialize warm-hover warm-completion save-batch-100 invalid-sync cancellation-storm; do
      "$BENCH" --scenario "$scenario" --mode stdio --deterministic --server "$SERVER" >> "$OUT"
    done
    ;;
  perf)
    OUT="$OUT_DIR/perf.jsonl"
    samples="${SEAL_LSP_BENCH_SAMPLES:-3}"
    "$BENCH" --scenario all --mode both --samples "$samples" --server "$SERVER" > "$OUT"
    ;;
  *)
    echo "usage: $0 smoke|perf" >&2
    exit 2
    ;;
esac

python3 - "$OUT" "$THRESHOLDS" "$KEY" "$LANE" <<'PY'
import json
import sys

path, thresholds_path, key, lane = sys.argv[1:5]
config = json.load(open(thresholds_path, encoding="utf-8"))
limits = config.get("machines", {}).get(key, config["default"])
rss_limit = limits.get("rssKiB")
summaries = {}
samples = []
for line in open(path, encoding="utf-8"):
    row = json.loads(line)
    if row.get("kind") == "summary":
        summaries[(row["scenario"], row["mode"])] = row
    elif row.get("kind") == "sample":
        samples.append(row)

if not summaries:
    raise SystemExit(f"{path}: no benchmark summary")

failures = []
for (scenario, mode), row in summaries.items():
    if mode == "inproc" and scenario not in limits.get("inproc", {}):
        continue
    limit = limits.get(mode, {}).get(scenario)
    if limit is None:
        failures.append(f"{scenario}/{mode}: no threshold for key {key}")
        continue
    p95 = row["latencyUs"]["p95"]
    if p95 > limit["p95Us"]:
        failures.append(f"{scenario}/{mode}: p95 {p95} us > {limit['p95Us']} us")
    rss = row.get("rssKbMax") or row.get("metrics", {}).get("rssKb") or 0
    if rss_limit is not None and rss > rss_limit:
        failures.append(f"{scenario}/{mode}: RSS {rss} KiB > {rss_limit} KiB")

for row in samples:
    scenario = row.get("scenario")
    mode = row.get("mode")
    metrics = row.get("metrics", {})
    if row.get("rssKb", 0) > (rss_limit or row.get("rssKb", 0)):
        failures.append(f"{scenario}/{mode}: sample RSS {row['rssKb']} KiB > {rss_limit} KiB")
    if scenario == "cancellation-storm":
        details = row.get("details", {})
        if details.get("answered") != details.get("requests"):
            failures.append(f"cancellation-storm: answered {details.get('answered')} != requests {details.get('requests')}")
        counters = metrics.get("counters", {})
        if counters.get("cancelledRequests", 0) < details.get("requests", 0):
            failures.append(f"cancellation-storm: cancelledRequests {counters.get('cancelledRequests')} < requests {details.get('requests')}")
        observation = details.get("observationP95Us", 0)
        limit = limits.get("stdio", {}).get("cancellation-storm", {})
        ceiling = limit.get("observationP95Us", 0)
        if observation <= 0:
            failures.append("cancellation-storm: cancellation observation was not recorded")
        elif ceiling and observation > ceiling:
            failures.append(f"cancellation-storm: observation p95 {observation} us > {ceiling} us")
        if counters.get("staleResults", 0) or counters.get("droppedResults", 0):
            failures.append("cancellation-storm: stale or dropped result was counted")

if failures:
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    raise SystemExit(1)
print(f"{lane}: {len(summaries)} summaries, {len(samples)} samples passed for {key}")
PY
