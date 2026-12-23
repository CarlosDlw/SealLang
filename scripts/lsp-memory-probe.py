#!/usr/bin/env python3
"""Open files in seal-lsp and sample process-tree memory under a hard limit.

The probe speaks LSP over stdio, opens a small list of files one by one, and
requests pull diagnostics for each file. It samples RSS and virtual memory for
the server and all descendants. A combined RSS limit kills the process group
before the machine runs out of memory; RLIMIT_AS is also applied to the server
as a hard per-process allocation cap.
"""

import argparse
import json
import os
import resource
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

MIB = 1024 * 1024
DEFAULT_FILES = [
    "src/lib.sl",
    "src/globals.sl",
    "src/functions.sl",
    "src/ffi/globals.sl",
    "src/ffi/constant_scalars.sl",
    "tests/globals.sl",
]


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Open Seal files in seal-lsp and measure memory usage with a hard cap."
    )
    parser.add_argument("--root", default=".", help="Workspace root (default: current directory).")
    parser.add_argument(
        "--server",
        default=None,
        help="seal-lsp binary (default: built seal-lsp next to this script, SEAL_LSP, or PATH).",
    )
    parser.add_argument(
        "--file",
        action="append",
        dest="files",
        help="File to open, relative to the root. May be repeated. Replaces the default list.",
    )
    parser.add_argument("--limit-mb", type=int, default=1024, help="Combined process-tree RSS limit in MiB (default: 1024).")
    parser.add_argument(
        "--address-limit-mb",
        type=int,
        default=None,
        help="RLIMIT_AS hard cap in MiB for every process (default: twice --limit-mb).",
    )
    parser.add_argument("--interval", type=float, default=0.25, help="Memory sample interval in seconds (default: 0.25).")
    parser.add_argument("--print-interval", type=float, default=2.0, help="Live print interval in seconds (default: 2).")
    parser.add_argument("--init-timeout", type=float, default=30.0, help="Initialize timeout in seconds (default: 30).")
    parser.add_argument("--request-timeout", type=float, default=15.0, help="Per-request timeout in seconds (default: 15).")
    parser.add_argument("--open-delay", type=float, default=0.5, help="Wait after didOpen before requesting diagnostics (default: 0.5).")
    parser.add_argument("--settle", type=float, default=2.0, help="Settle time after initialized and after all files (default: 2).")
    parser.add_argument("--shutdown-timeout", type=float, default=5.0, help="Shutdown timeout in seconds (default: 5).")
    parser.add_argument("--threads", type=int, default=None, help="Pass --threads to seal-lsp.")
    parser.add_argument("--log-level", default="info", help="seal-lsp log level (default: info).")
    parser.add_argument("--status", action="store_true", help="Query seal/status after each phase.")
    parser.add_argument("--output-prefix", default=None, help="Path prefix for sample and event logs.")
    return parser.parse_args()


def resolve_server(explicit: str | None) -> str:
    if explicit:
        return explicit
    script_dir = Path(__file__).resolve().parent
    candidate = script_dir.parent / "target" / "release" / "seal-lsp"
    if candidate.is_file() and os.access(candidate, os.X_OK):
        return str(candidate)
    env_server = os.environ.get("SEAL_LSP")
    if env_server:
        return env_server
    found = shutil.which("seal-lsp")
    return found if found else "seal-lsp"


def read_process_status(pid: int) -> tuple[int, int, int] | None:
    try:
        with open(f"/proc/{pid}/status", "r", encoding="utf-8", errors="replace") as status_file:
            values = {}
            for line in status_file:
                if line.startswith(("VmRSS:", "VmSize:", "Threads:")):
                    key, rest = line.split(":", 1)
                    values[key] = int(rest.strip().split()[0])
        return values.get("VmRSS", 0), values.get("VmSize", 0), values.get("Threads", 0)
    except (FileNotFoundError, ProcessLookupError, PermissionError, ValueError):
        return None


def child_pids(pid: int) -> list[int]:
    children = []
    task_dir = f"/proc/{pid}/task"
    try:
        tids = os.listdir(task_dir)
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        return children
    for tid in tids:
        try:
            with open(f"{task_dir}/{tid}/children", "r", encoding="utf-8", errors="replace") as children_file:
                for token in children_file.read().split():
                    children.append(int(token))
        except (FileNotFoundError, ProcessLookupError, PermissionError, ValueError):
            continue
    return children


def process_tree(pid: int) -> list[int]:
    found = []
    queue = [pid]
    seen = set()
    while queue:
        current = queue.pop()
        if current in seen:
            continue
        seen.add(current)
        found.append(current)
        queue.extend(child_pids(current))
    return found


class RpcClient:
    def __init__(self, proc, events):
        self.proc = proc
        self.events = events
        self.write_lock = threading.Lock()
        self.condition = threading.Condition()
        self.responses = {}
        self.closed = False
        self.published_diagnostics = 0
        self.log_messages = 0
        self.reader = threading.Thread(target=self._reader, name="lsp-reader", daemon=True)
        self.reader.start()

    def _log_event(self, kind: str, **fields) -> None:
        self.events.write(json.dumps({"kind": kind, **fields}, separators=(",", ":")) + "\n")
        self.events.flush()

    def _write(self, message: dict) -> None:
        body = json.dumps(message, separators=(",", ":")).encode("utf-8")
        frame = b"Content-Length: %d\r\n\r\n" % len(body) + body
        with self.write_lock:
            try:
                self.proc.stdin.write(frame)
                self.proc.stdin.flush()
            except (BrokenPipeError, OSError, ValueError):
                self.closed = True
                with self.condition:
                    self.condition.notify_all()

    def send_notification(self, method: str, params: dict | None) -> None:
        self._write({"jsonrpc": "2.0", "method": method, "params": params})

    def send_request(self, request_id: int, method: str, params: dict | None) -> None:
        self._write({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})

    def _read_message(self) -> dict | None:
        headers = {}
        while True:
            line = self.proc.stdout.readline()
            if not line:
                return None
            if line in (b"\r\n", b"\n"):
                break
            text = line.decode("ascii", errors="replace").strip()
            if ":" in text:
                key, value = text.split(":", 1)
                headers[key.strip().lower()] = value.strip()
        try:
            length = int(headers.get("content-length", "0"))
        except ValueError:
            return None
        if length <= 0:
            return None
        chunks = []
        remaining = length
        while remaining > 0:
            chunk = self.proc.stdout.read(remaining)
            if not chunk:
                return None
            chunks.append(chunk)
            remaining -= len(chunk)
        try:
            return json.loads(b"".join(chunks))
        except (UnicodeDecodeError, json.JSONDecodeError):
            return None

    def _answer_server_request(self, message: dict) -> None:
        request_id = message["id"]
        method = message.get("method", "")
        params = message.get("params") or {}
        if method == "workspace/configuration":
            result = [None] * len(params.get("items", []))
        elif method == "workspace/applyEdit":
            result = {"applied": False}
        else:
            result = None
        self._log_event("server_request", method=method, id=request_id)
        self._write({"jsonrpc": "2.0", "id": request_id, "result": result})

    def _handle_notification(self, message: dict) -> None:
        method = message.get("method", "")
        params = message.get("params") or {}
        if method == "textDocument/publishDiagnostics":
            count = len(params.get("diagnostics", []))
            self.published_diagnostics += 1
            self._log_event(
                "publishDiagnostics",
                uri=params.get("uri"),
                version=params.get("version"),
                count=count,
            )
        elif method == "window/logMessage":
            self.log_messages += 1
            self._log_event("logMessage", level=params.get("type"), message=params.get("message"))
        elif method == "$/progress":
            token = params.get("token")
            value = params.get("value") or {}
            self._log_event("progress", token=token, kind=value.get("kind"))

    def _reader(self) -> None:
        try:
            while True:
                message = self._read_message()
                if message is None:
                    break
                if "id" in message and "method" in message:
                    self._answer_server_request(message)
                elif "id" in message and "method" not in message:
                    with self.condition:
                        self.responses[message["id"]] = message
                        self.condition.notify_all()
                else:
                    self._handle_notification(message)
        finally:
            self.closed = True
            with self.condition:
                self.condition.notify_all()

    def wait_response(self, request_id: int, timeout: float, should_abort) -> tuple[dict | None, str]:
        deadline = time.monotonic() + timeout
        while True:
            with self.condition:
                if request_id in self.responses:
                    return self.responses.pop(request_id), "ok"
                if self.closed:
                    return None, "closed"
            if should_abort():
                return None, "aborted"
            if time.monotonic() >= deadline:
                return None, "timeout"
            time.sleep(0.05)


class MemorySampler(threading.Thread):
    def __init__(self, proc, limit_mb: int, interval: float, print_interval: float, sample_file, start_time):
        super().__init__(name="memory-sampler", daemon=True)
        self.proc = proc
        self.limit_mb = limit_mb
        self.interval = interval
        self.print_interval = print_interval
        self.sample_file = sample_file
        self.start_time = start_time
        self.stop_event = threading.Event()
        self.phase_lock = threading.Lock()
        self.phase = "spawn"
        self.phase_peaks = {}
        self.max_tree_kb = 0
        self.max_parent_kb = 0
        self.max_vsz_kb = 0
        self.max_threads = 0
        self.sample_count = 0
        self.limit_exceeded = False
        self.killed_at = None
        self.last_print_time = -1e9
        self.last_printed_phase = None

    def set_phase(self, phase: str) -> None:
        with self.phase_lock:
            self.phase = phase

    def get_phase(self) -> str:
        with self.phase_lock:
            return self.phase

    def kill_group(self) -> None:
        try:
            os.killpg(self.proc.pid, signal.SIGTERM)
        except (ProcessLookupError, PermissionError):
            return
        deadline = time.monotonic() + 1.0
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                return
            time.sleep(0.05)
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass

    def _sample_once(self) -> bool:
        if self.proc.poll() is not None:
            return False
        elapsed = time.monotonic() - self.start_time
        phase = self.get_phase()
        pids = process_tree(self.proc.pid)
        parent_status = read_process_status(self.proc.pid)
        parent_rss = parent_status[0] if parent_status else 0
        parent_vsz = parent_status[1] if parent_status else 0
        parent_threads = parent_status[2] if parent_status else 0
        tree_rss = 0
        tree_threads = 0
        for pid in pids:
            status = read_process_status(pid)
            if status:
                tree_rss += status[0]
                tree_threads += status[2]
        tree_rss_mib = tree_rss / 1024.0
        self.sample_count += 1
        self.max_tree_kb = max(self.max_tree_kb, tree_rss)
        self.max_parent_kb = max(self.max_parent_kb, parent_rss)
        self.max_vsz_kb = max(self.max_vsz_kb, parent_vsz)
        self.max_threads = max(self.max_threads, tree_threads)
        peak = self.phase_peaks.setdefault(phase, {"parent": 0, "vsz": 0, "tree": 0, "threads": 0})
        peak["parent"] = max(peak["parent"], parent_rss)
        peak["vsz"] = max(peak["vsz"], parent_vsz)
        peak["tree"] = max(peak["tree"], tree_rss)
        peak["threads"] = max(peak["threads"], tree_threads)
        print_row = (
            phase != self.last_printed_phase
            or elapsed - self.last_print_time >= self.print_interval
        )
        self.sample_file.write(
            f"{elapsed:.3f}\t{phase}\t{parent_rss}\t{parent_vsz}\t{parent_threads}\t{tree_rss}\t{tree_threads}\t{len(pids)}\n"
        )
        self.sample_file.flush()
        if tree_rss > self.limit_mb * 1024:
            if not self.limit_exceeded:
                self.limit_exceeded = True
                self.killed_at = elapsed
                print(
                    f"[{elapsed:7.2f}s] LIMIT EXCEEDED phase={phase} tree={tree_rss_mib:.1f} MiB "
                    f"limit={self.limit_mb} MiB; killing process group",
                    flush=True,
                )
                self.kill_group()
            return False
        if print_row:
            print(
                f"[{elapsed:7.2f}s] {phase:<34} parent={parent_rss / 1024.0:7.1f} MiB "
                f"vsz={parent_vsz / 1024.0:7.1f} MiB tree={tree_rss_mib:7.1f} MiB "
                f"threads={tree_threads} procs={len(pids)}",
                flush=True,
            )
            self.last_print_time = elapsed
            self.last_printed_phase = phase
        return True

    def run(self) -> None:
        while not self.stop_event.is_set():
            if not self._sample_once():
                if self.proc.poll() is not None:
                    break
            if self.stop_event.wait(self.interval):
                break


def child_limit_setup(address_limit_mb: int):
    def apply_limit() -> None:
        limit = address_limit_mb * MIB
        resource.setrlimit(resource.RLIMIT_AS, (limit, limit))

    return apply_limit


def main() -> int:
    args = parse_args()
    root = Path(args.root).resolve()
    if not root.is_dir():
        print(f"root is not a directory: {root}", file=sys.stderr)
        return 2
    server = resolve_server(args.server)
    server_command = [server, "--stdio", "--log-level", args.log_level]
    if args.threads is not None:
        server_command.extend(["--threads", str(args.threads)])

    file_names = args.files if args.files else DEFAULT_FILES
    selected = []
    for name in file_names:
        path = Path(name)
        if not path.is_absolute():
            path = root / path
        path = path.resolve()
        try:
            rel = path.relative_to(root).as_posix()
        except ValueError:
            rel = path.as_posix()
        if not path.is_file():
            print(f"skip missing file: {rel}", file=sys.stderr)
            continue
        selected.append((rel, path))
    if not selected:
        print("no files to open", file=sys.stderr)
        return 2

    address_limit_mb = args.address_limit_mb if args.address_limit_mb is not None else args.limit_mb * 2
    prefix = args.output_prefix or f"/tmp/seal-lsp-memory-{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
    server_log_path = prefix + ".server.log"
    stderr_path = prefix + ".stderr.log"
    events_path = prefix + ".events.jsonl"
    samples_path = prefix + ".samples.tsv"
    server_command.extend(["--log-file", server_log_path])
    print(f"root: {root}", flush=True)
    print(f"server: {' '.join(server_command)}", flush=True)
    print(f"files: {', '.join(rel for rel, _ in selected)}", flush=True)
    print(
        f"limit: tree RSS <= {args.limit_mb} MiB (kills group); "
        f"RLIMIT_AS <= {address_limit_mb} MiB per process (hard allocation cap)",
        flush=True,
    )
    print(f"logs: {prefix}.*", flush=True)

    samples_file = open(samples_path, "w", encoding="utf-8")
    events_file = open(events_path, "w", encoding="utf-8")
    stderr_file = open(stderr_path, "w", encoding="utf-8")
    samples_file.write("elapsed_s\tphase\tparent_rss_kb\tparent_vsz_kb\tparent_threads\ttree_rss_kb\ttree_threads\tprocs\n")

    start_time = time.monotonic()
    try:
        proc = subprocess.Popen(
            server_command,
            cwd=str(root),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=stderr_file,
            preexec_fn=child_limit_setup(address_limit_mb),
            start_new_session=True,
        )
    except OSError as error:
        print(f"failed to start server: {error}", file=sys.stderr)
        return 2

    sampler = MemorySampler(proc, args.limit_mb, args.interval, args.print_interval, samples_file, start_time)
    sampler.set_phase("initialize")
    client = RpcClient(proc, events_file)
    sampler.start()
    next_id = 1
    timeouts = 0
    errors = 0
    opened = []

    def abort_request() -> bool:
        return sampler.limit_exceeded or proc.poll() is not None

    def request(method: str, params: dict | None, timeout: float) -> tuple[dict | None, str]:
        nonlocal next_id
        request_id = next_id
        next_id += 1
        client.send_request(request_id, method, params)
        return client.wait_response(request_id, timeout, abort_request)

    def print_status(label: str) -> None:
        if not args.status:
            return
        response, status = request("seal/status", None, args.request_timeout)
        if status != "ok" or not response or "result" not in response:
            print(f"status {label}: {status} {response}", flush=True)
            return
        payload = response["result"]
        background = payload.get("background", {})
        cache = payload.get("semanticCache", {})
        views = payload.get("views", {})
        print(
            f"status {label}: rev={payload.get('revision')} "
            f"open={payload.get('openDocuments')} "
            f"packages={payload.get('projectPackages')} "
            f"files={payload.get('primaryFiles')}/{payload.get('projectFiles')} "
            f"headerRunning={background.get('headerPassRunning')} "
            f"published={payload.get('publishedFiles')} "
            f"sweep={payload.get('sweepRemaining')} "
            f"semCache=({cache.get('files')}f/{cache.get('packages')}p/{cache.get('bytes')}B) "
            f"views={views.get('loaded')}/{views.get('installed')} "
            f"released={views.get('released')} "
            f"rssKiB={payload.get('metrics', {}).get('rssKiB')}",
            flush=True,
        )

    root_uri = root.as_uri()
    init_params = {
        "processId": os.getpid(),
        "clientInfo": {"name": "seal-lsp-memory-probe", "version": "1"},
        "rootUri": root_uri,
        "rootPath": str(root),
        "workspaceFolders": [{"uri": root_uri, "name": root.name}],
        "capabilities": {
            "general": {"positionEncodings": ["utf-8"]},
            "workspace": {"workspaceFolders": True},
            "textDocument": {
                "synchronization": {"dynamicRegistration": False},
                "publishDiagnostics": {"relatedInformation": True},
                "diagnostic": {"dynamicRegistration": False, "relatedDocumentSupport": False},
            },
        },
        "initializationOptions": None,
    }
    init_response, init_status = request("initialize", init_params, args.init_timeout)
    if init_status != "ok" or init_response is None or "error" in init_response:
        print(f"initialize failed: status={init_status} response={init_response}", flush=True)
        errors += 1
    else:
        client.send_notification("initialized", {})
        sampler.set_phase("workspace-idle")
        time.sleep(args.settle)
        print_status("workspace-idle")

        for rel, path in selected:
            if abort_request():
                break
            try:
                text = path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError) as error:
                print(f"skip unreadable file {rel}: {error}", flush=True)
                errors += 1
                continue
            uri = path.as_uri()
            sampler.set_phase(f"open:{rel}")
            client.send_notification(
                "textDocument/didOpen",
                {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "seal",
                        "version": 1,
                        "text": text,
                    }
                },
            )
            opened.append(rel)
            time.sleep(args.open_delay)
            if abort_request():
                break
            sampler.set_phase(f"diagnostic:{rel}")
            response, status = request(
                "textDocument/diagnostic",
                {"textDocument": {"uri": uri}},
                args.request_timeout,
            )
            if status != "ok":
                timeouts += 1
                print(f"diagnostic {rel}: {status}", flush=True)
                if status in ("closed", "aborted"):
                    break
            elif response is not None and "error" in response:
                errors += 1
                print(f"diagnostic {rel}: error={response['error']}", flush=True)
            else:
                result = (response or {}).get("result") or {}
                items = result.get("items") or []
                print(f"diagnostic {rel}: {len(items)} item(s)", flush=True)
            print_status(f"after:{rel}")

        if not abort_request():
            sampler.set_phase("final-idle")
            if args.status and args.settle >= 1.0:
                elapsed_idle = 0.0
                while elapsed_idle < args.settle and not abort_request():
                    step = min(1.0, args.settle - elapsed_idle)
                    time.sleep(step)
                    elapsed_idle += step
                    print_status(f"final-idle+{elapsed_idle:.1f}s")
            else:
                time.sleep(args.settle)
                print_status("final-idle")

    shutdown_status = "not-sent"
    if proc.poll() is None and not sampler.limit_exceeded:
        sampler.set_phase("shutdown")
        response, shutdown_status = request("shutdown", None, args.shutdown_timeout)
        if shutdown_status != "ok":
            errors += 1
        client.send_notification("exit", None)
        try:
            proc.wait(timeout=args.shutdown_timeout)
        except subprocess.TimeoutExpired:
            errors += 1
            shutdown_status = "exit-timeout"
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            proc.wait(timeout=2.0)
    elif proc.poll() is None:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        proc.wait(timeout=2.0)

    sampler.stop_event.set()
    sampler.join(timeout=2.0)
    elapsed = time.monotonic() - start_time
    exit_status = proc.poll()

    events_file.close()
    samples_file.close()
    stderr_file.close()

    print("", flush=True)
    print("==== summary ====")
    print(f"elapsed: {elapsed:.2f}s")
    print(f"peak parent RSS: {sampler.max_parent_kb / 1024.0:.1f} MiB")
    print(f"peak parent VSZ: {sampler.max_vsz_kb / 1024.0:.1f} MiB")
    print(f"peak tree RSS:   {sampler.max_tree_kb / 1024.0:.1f} MiB")
    print(f"peak threads:    {sampler.max_threads}")
    print(f"limit exceeded:  {sampler.limit_exceeded}")
    print(f"server exit:     {exit_status} (shutdown={shutdown_status})")
    print(
        f"files opened:    {len(opened)}/{len(selected)} ({', '.join(opened)}); "
        f"published diagnostics: {client.published_diagnostics}; log messages: {client.log_messages}"
    )
    print("phase peaks:")
    for phase, peak in sampler.phase_peaks.items():
        print(
            f"  {phase:<34} parent={peak['parent'] / 1024.0:7.1f} MiB "
            f"vsz={peak['vsz'] / 1024.0:7.1f} MiB "
            f"tree={peak['tree'] / 1024.0:7.1f} MiB threads={peak['threads']}"
        )
    print(f"server log: {server_log_path}")
    print(f"server stderr: {stderr_path}")
    print(f"events: {events_path}")
    print(f"samples: {samples_path}")

    if sampler.limit_exceeded:
        return 1
    if exit_status not in (0, None) or errors:
        return 2
    if timeouts:
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main())
