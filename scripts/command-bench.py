#!/usr/bin/env python3
"""Measure seal project commands and exercise end-to-end cache behavior.

The script copies the self-contained fixture under
`benchmarks/command-performance` into a scratch directory, runs `check`,
`build`, and `test` at the requested job counts in uncached, cold-cache, and
warm-cache modes, and records wall time, CPU time, and peak RSS for each run.
It also runs end-to-end checks for memory budgets, grouped and explicit test
selection, filters/retries/timeouts, cache pruning, verification, and clean.

Only the Python standard library is used. Measurements use `os.wait4`, like the
project's other timing probes, and require Linux `/proc` for the memory values
reported by the `wait4` rusage record.
"""

import argparse
import json
import os
import shutil
import statistics
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_FIXTURE = ROOT / "benchmarks" / "command-performance"
DEFAULT_SEAL = ROOT / "target" / "release" / "seal"
DEFAULT_WORK = ROOT / "target" / "tmp" / "command-bench"

RSS_DIVISOR = 1024 * 1024 if sys.platform == "darwin" else 1024
ISOLATED_ENVIRONMENT = (
    "SEAL_CONFIG",
    "SEAL_MEMORY_BUDGET",
    "SEAL_JOBS",
    "SEAL_TARGET",
    "SEAL_PROFILE",
    "SEAL_MACRO_CACHE_DIR",
    "SEAL_CACHE_DIR",
    "SEAL_CACHE_MAX_SIZE",
    "SEAL_REMOTE_URL",
    "SEAL_REMOTE_EXECUTION",
    "SEAL_REMOTE_REQUIRE",
)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Measure seal check/build/test and verify cache workflows on a fixture."
    )
    parser.add_argument(
        "--fixture",
        type=Path,
        default=DEFAULT_FIXTURE,
        help=f"Seal fixture directory (default: {DEFAULT_FIXTURE.relative_to(ROOT)}).",
    )
    parser.add_argument(
        "--seal",
        type=Path,
        default=DEFAULT_SEAL,
        help=f"seal binary (default: {DEFAULT_SEAL.relative_to(ROOT)}).",
    )
    parser.add_argument(
        "--work-dir",
        type=Path,
        default=DEFAULT_WORK,
        help=f"scratch directory (default: {DEFAULT_WORK.relative_to(ROOT)}).",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        nargs="+",
        default=[1, 2, 4],
        help="Job counts to measure (default: 1 2 4).",
    )
    parser.add_argument(
        "--repeats",
        type=int,
        default=1,
        help="Complete matrix repeats; summary uses the median (default: 1).",
    )
    parser.add_argument(
        "--modes",
        nargs="+",
        choices=("uncached", "cold", "warm"),
        default=["uncached", "cold", "warm"],
        help="Measured cache modes (default: uncached cold warm).",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "target" / "tmp" / "command-bench.json",
        help="JSON report path (default: target/tmp/command-bench.json).",
    )
    parser.add_argument(
        "--skip-e2e",
        action="store_true",
        help="Measure only the command matrix and skip the end-to-end workflow checks.",
    )
    return parser.parse_args()


def isolated_environment(work_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    for name in ISOLATED_ENVIRONMENT:
        env.pop(name, None)
    env["SEAL_CONFIG"] = str((work_dir / "no-user-config.toml").resolve())
    env["NO_COLOR"] = "1"
    return env


def copy_fixture(fixture: Path, destination: Path) -> None:
    if destination.exists():
        shutil.rmtree(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(fixture, destination)
    generated = destination / "seal"
    if generated.exists():
        shutil.rmtree(generated)


def measured_run(
    seal: Path,
    project: Path,
    arguments: list[str],
    env: dict[str, str],
    log_dir: Path,
    label: str,
) -> dict:
    log_dir.mkdir(parents=True, exist_ok=True)
    stdout_path = log_dir / f"{label}.stdout"
    stderr_path = log_dir / f"{label}.stderr"
    argv = [
        str(seal),
        "--project",
        str(project),
        "--color",
        "never",
        *arguments,
    ]
    started = time.perf_counter()
    pid = os.fork()
    if pid == 0:
        try:
            os.chdir(project)
            out_fd = os.open(stdout_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
            err_fd = os.open(stderr_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
            os.dup2(out_fd, 1)
            os.dup2(err_fd, 2)
            if out_fd > 2:
                os.close(out_fd)
            if err_fd > 2:
                os.close(err_fd)
            os.execve(argv[0], argv, env)
        except BaseException as error:  # pragma: no cover - child failure path
            try:
                os.write(2, f"cannot execute seal: {error}\n".encode("utf-8"))
            except OSError:
                pass
            os._exit(127)
    _, status, usage = os.wait4(pid, 0)
    wall = time.perf_counter() - started
    code = os.waitstatus_to_exitcode(status)
    return {
        "exit": code,
        "wall_s": round(wall, 4),
        "user_s": round(usage.ru_utime, 4),
        "sys_s": round(usage.ru_stime, 4),
        "maxrss_mib": round(usage.ru_maxrss / RSS_DIVISOR, 2),
        "stdout": str(stdout_path),
        "stderr": str(stderr_path),
    }


def read_logs(result: dict) -> str:
    text = ""
    for key in ("stdout", "stderr"):
        path = Path(result[key])
        try:
            text += path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            pass
    return text


def require_run(result: dict, label: str) -> None:
    if result["exit"] != 0:
        logs = read_logs(result)
        raise RuntimeError(
            f"{label} failed with exit {result['exit']}\n{logs[-4000:]}"
        )


def aggregate(samples: list[dict]) -> list[dict]:
    grouped: dict[tuple[int, str, str], list[dict]] = {}
    for sample in samples:
        key = (sample["jobs"], sample["command"], sample["mode"])
        grouped.setdefault(key, []).append(sample)
    summary = []
    for jobs, command, mode in sorted(
        grouped,
        key=lambda key: (key[1], key[0], ("uncached", "cold", "warm").index(key[2])),
    ):
        runs = grouped[(jobs, command, mode)]
        summary.append(
            {
                "command": command,
                "jobs": jobs,
                "mode": mode,
                "runs": len(runs),
                "wall_s": round(statistics.median(r["wall_s"] for r in runs), 4),
                "user_s": round(statistics.median(r["user_s"] for r in runs), 4),
                "sys_s": round(statistics.median(r["sys_s"] for r in runs), 4),
                "maxrss_mib": round(
                    statistics.median(r["maxrss_mib"] for r in runs), 2
                ),
                "exit": runs[0]["exit"],
            }
        )
    return summary


def measure_matrix(
    args: argparse.Namespace,
    env: dict[str, str],
    work_dir: Path,
) -> list[dict]:
    samples: list[dict] = []
    for repeat in range(args.repeats):
        repeat_dir = work_dir / f"repeat-{repeat}"
        log_dir = repeat_dir / "logs"
        for command in ("check", "build", "test"):
            for jobs in args.jobs:
                if "uncached" in args.modes:
                    project = repeat_dir / f"{command}-j{jobs}-uncached"
                    copy_fixture(args.fixture, project)
                    result = measured_run(
                        args.seal,
                        project,
                        [command, "--jobs", str(jobs), "--no-cache"],
                        env,
                        log_dir,
                        f"r{repeat}-{command}-j{jobs}-uncached",
                    )
                    require_run(result, f"{command} jobs={jobs} uncached")
                    samples.append(
                        {
                            "repeat": repeat,
                            "command": command,
                            "jobs": jobs,
                            "mode": "uncached",
                            **{k: result[k] for k in ("exit", "wall_s", "user_s", "sys_s", "maxrss_mib")},
                        }
                    )
                if "cold" in args.modes or "warm" in args.modes:
                    project = repeat_dir / f"{command}-j{jobs}-cache"
                    copy_fixture(args.fixture, project)
                    cold = measured_run(
                        args.seal,
                        project,
                        [command, "--jobs", str(jobs)],
                        env,
                        log_dir,
                        f"r{repeat}-{command}-j{jobs}-cold",
                    )
                    require_run(cold, f"{command} jobs={jobs} cold")
                    if "cold" in args.modes:
                        samples.append(
                            {
                                "repeat": repeat,
                                "command": command,
                                "jobs": jobs,
                                "mode": "cold",
                                **{k: cold[k] for k in ("exit", "wall_s", "user_s", "sys_s", "maxrss_mib")},
                            }
                        )
                    if "warm" in args.modes:
                        warm = measured_run(
                            args.seal,
                            project,
                            [command, "--jobs", str(jobs)],
                            env,
                            log_dir,
                            f"r{repeat}-{command}-j{jobs}-warm",
                        )
                        require_run(warm, f"{command} jobs={jobs} warm")
                        samples.append(
                            {
                                "repeat": repeat,
                                "command": command,
                                "jobs": jobs,
                                "mode": "warm",
                                **{k: warm[k] for k in ("exit", "wall_s", "user_s", "sys_s", "maxrss_mib")},
                            }
                        )
    return samples


def parse_total_bytes(output: str) -> int:
    for line in output.splitlines():
        if line.startswith("total:"):
            inner = line.split("(", 1)[1].split(" bytes", 1)[0]
            return int(inner.strip())
    raise RuntimeError(f"cache stats did not print a total:\n{output}")


def run_e2e(
    args: argparse.Namespace,
    env: dict[str, str],
    work_dir: Path,
) -> list[dict]:
    e2e_root = work_dir / "e2e"
    log_dir = e2e_root / "logs"
    results: list[dict] = []

    def invoke(name: str, project: Path, arguments: list[str]) -> tuple[dict, str]:
        result = measured_run(args.seal, project, arguments, env, log_dir, f"e2e-{name}")
        require_run(result, f"e2e {name}")
        return result, read_logs(result)

    def finish(name: str, result: dict) -> None:
        results.append(
            {
                "name": name,
                "exit": result["exit"],
                "wall_s": result["wall_s"],
                "user_s": result["user_s"],
                "sys_s": result["sys_s"],
                "maxrss_mib": result["maxrss_mib"],
            }
        )

    project = e2e_root / "check-no-target"
    copy_fixture(args.fixture, project)
    result, _ = invoke(
        "check-memory-budget",
        project,
        ["check", "--jobs", "4", "--memory-budget", "512"],
    )
    if (project / "seal" / "target").exists():
        raise RuntimeError("seal check must not write seal/target")
    finish("check-memory-budget-no-target", result)

    project = e2e_root / "build-memory-budget"
    copy_fixture(args.fixture, project)
    result, _ = invoke(
        "build-memory-budget",
        project,
        ["build", "--jobs", "4", "--memory-budget", "512"],
    )
    if not (project / "seal" / "target" / "dev").is_dir():
        raise RuntimeError("seal build did not write seal/target/dev")
    finish("build-memory-budget", result)

    project = e2e_root / "test-default"
    copy_fixture(args.fixture, project)
    result, logs = invoke("test-default", project, ["test", "--jobs", "2"])
    if "10 passed" not in logs or "noisy::noisy_output" not in logs:
        raise RuntimeError(f"default test run is missing expected results:\n{logs}")
    finish("test-default", result)

    project = e2e_root / "test-grouped"
    copy_fixture(args.fixture, project)
    result, logs = invoke("test-grouped", project, ["test", "tests", "--jobs", "2"])
    if "9 passed" not in logs or "unit_total" in logs:
        raise RuntimeError(f"grouped test selection is wrong:\n{logs}")
    finish("test-grouped-selection", result)

    project = e2e_root / "test-explicit"
    copy_fixture(args.fixture, project)
    result, logs = invoke("test-explicit", project, ["test", "case_0", "--jobs", "2"])
    if "1 passed" not in logs or "case_0::case" not in logs:
        raise RuntimeError(f"explicit test selection is wrong:\n{logs}")
    finish("test-explicit-selection", result)

    project = e2e_root / "test-filter-retries-timeout"
    copy_fixture(args.fixture, project)
    result, logs = invoke(
        "test-filter-retries-timeout",
        project,
        [
            "test",
            "--filter",
            "case_0",
            "--retries",
            "1",
            "--timeout",
            "30",
            "--jobs",
            "2",
        ],
    )
    if "1 passed" not in logs or "case_0::case" not in logs:
        raise RuntimeError(f"filtered test selection is wrong:\n{logs}")
    finish("test-filter-retries-timeout", result)

    project = e2e_root / "cache-prune"
    copy_fixture(args.fixture, project)
    invoke("cache-prune-build", project, ["build", "--jobs", "2"])
    old_entry = project / "seal" / "cache" / "expand" / "old-entry"
    old_entry.parent.mkdir(parents=True, exist_ok=True)
    old_entry.write_bytes(b"old" * 200_000)
    old_time = time.time() - 90_000
    os.utime(old_entry, (old_time, old_time))
    budget = 262_144
    result, prune_logs = invoke(
        "cache-prune",
        project,
        ["cache", "prune", "--max-size", str(budget), "--older-than", "60"],
    )
    if old_entry.exists():
        raise RuntimeError("cache prune did not remove the old expansion entry")
    if "removed" not in prune_logs:
        raise RuntimeError(f"cache prune did not report removals:\n{prune_logs}")
    result_stats, stats_logs = invoke("cache-stats", project, ["cache", "stats"])
    total = parse_total_bytes(stats_logs)
    if total > budget:
        raise RuntimeError(f"cache prune left {total} bytes above budget {budget}:\n{stats_logs}")
    invoke("cache-verify", project, ["cache", "verify"])
    finish("cache-prune-stats-verify", result)
    finish("cache-prune-budget", result_stats)
    result, _ = invoke("clean", project, ["clean"])
    if (project / "seal" / "cache").exists() or (project / "seal" / "target").exists():
        raise RuntimeError("seal clean left project state behind")
    finish("clean", result)
    return results


def write_report(
    args: argparse.Namespace,
    samples: list[dict],
    summary: list[dict],
    e2e: list[dict],
) -> Path:
    report = {
        "fixture": str(args.fixture.resolve()),
        "seal": str(args.seal.resolve()),
        "platform": sys.platform,
        "cpus": os.cpu_count(),
        "repeats": args.repeats,
        "jobs": args.jobs,
        "modes": args.modes,
        "samples": samples,
        "summary": summary,
        "e2e": e2e,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return args.output


def main() -> int:
    args = parse_args()
    fixture = args.fixture.resolve()
    seal = args.seal.resolve()
    if not (fixture / "seal.toml").is_file():
        print(f"error: fixture manifest not found: {fixture / 'seal.toml'}", file=sys.stderr)
        return 2
    if not seal.is_file():
        print(f"error: seal binary not found: {seal}", file=sys.stderr)
        return 2
    work_dir = args.work_dir.resolve()
    if work_dir.exists():
        shutil.rmtree(work_dir)
    work_dir.mkdir(parents=True, exist_ok=True)
    env = isolated_environment(work_dir)
    try:
        samples = measure_matrix(args, env, work_dir)
        summary = aggregate(samples)
        e2e = [] if args.skip_e2e else run_e2e(args, env, work_dir)
    except RuntimeError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    output = write_report(args, samples, summary, e2e)
    print(
        f"{'command':<7} {'jobs':>4} {'mode':<8} "
        f"{'wall_s':>8} {'user_s':>8} {'sys_s':>8} {'rss_mib':>8}"
    )
    for row in summary:
        print(
            f"{row['command']:<7} {row['jobs']:>4} {row['mode']:<8} "
            f"{row['wall_s']:>8.3f} {row['user_s']:>8.3f} "
            f"{row['sys_s']:>8.3f} {row['maxrss_mib']:>8.1f}"
        )
    for row in e2e:
        print(
            f"e2e {row['name']}: exit={row['exit']} "
            f"wall={row['wall_s']:.3f}s rss={row['maxrss_mib']:.1f}MiB"
        )
    print(f"report: {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
