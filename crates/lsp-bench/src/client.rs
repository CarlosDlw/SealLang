//! A small stdio client for the benchmark harness.
//!
//! It speaks the same framed JSON-RPC protocol as an editor and only depends on
//! the standard library and `serde_json`.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// One running `seal-lsp` process.
pub struct StdioClient {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    buffered: Vec<Value>,
    next_id: i64,
    deterministic: bool,
}

impl StdioClient {
    /// Starts the server binary and connects to its stdio transport.
    pub fn start(
        server: Option<&Path>,
        deterministic: bool,
        envs: &[(&str, &str)],
    ) -> Result<Self, String> {
        let binary = resolve_server(server)?;
        let log_level = std::env::var("SEAL_LSP_BENCH_LOG").unwrap_or_else(|_| "off".to_owned());
        let mut command = Command::new(&binary);
        command
            .arg("--stdio")
            .arg("--log-level")
            .arg(log_level)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if deterministic {
            command.arg("--threads").arg("1");
        }
        for (name, value) in envs {
            command.env(name, value);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start `{}`: {error}", binary.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "the server has no stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "the server has no stdout".to_owned())?;
        let (sender, messages) = mpsc::channel();
        thread::Builder::new()
            .name("seal-lsp-bench-reader".to_owned())
            .spawn(move || read_frames(stdout, sender))
            .map_err(|error| format!("could not start the reader thread: {error}"))?;
        Ok(Self {
            child,
            stdin,
            messages,
            buffered: Vec::new(),
            next_id: 1,
            deterministic,
        })
    }

    /// Returns whether the server runs in deterministic single-worker mode.
    pub fn deterministic(&self) -> bool {
        self.deterministic
    }

    /// Returns the child process id.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Sends one JSON message.
    pub fn send(&mut self, message: Value) -> Result<(), String> {
        let body = serde_json::to_string(&message)
            .map_err(|error| format!("message serialization failed: {error}"))?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len())
            .map_err(|error| format!("header write failed: {error}"))?;
        self.stdin
            .write_all(body.as_bytes())
            .map_err(|error| format!("body write failed: {error}"))?;
        self.stdin
            .flush()
            .map_err(|error| format!("flush failed: {error}"))
    }

    /// Sends a notification.
    pub fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Returns the next unused request id.
    pub fn next_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Sends a request without waiting for its response.
    pub fn send_request(&mut self, id: i64, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
    }

    /// Sends a request and waits for the response with its id.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id();
        self.send_request(id, method, params)?;
        self.wait_for_response(id, Duration::from_secs(30))
    }

    /// Waits for a response with one exact id.
    pub fn wait_for_response(&mut self, id: i64, timeout: Duration) -> Result<Value, String> {
        self.wait_for(
            |message| message.get("id") == Some(&json!(id)) && message.get("method").is_none(),
            timeout,
        )
    }

    /// Waits for a server message that satisfies `predicate`.
    pub fn wait_for(
        &mut self,
        predicate: impl Fn(&Value) -> bool,
        timeout: Duration,
    ) -> Result<Value, String> {
        if let Some(position) = self.buffered.iter().position(&predicate) {
            return Ok(self.buffered.remove(position));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("timed out waiting for a server message".to_owned());
            }
            match self.messages.recv_timeout(remaining) {
                Ok(message) => {
                    if predicate(&message) {
                        return Ok(message);
                    }
                    self.buffered.push(message);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("timed out waiting for a server message".to_owned());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the server closed its output".to_owned());
                }
            }
        }
    }

    /// Initializes the server on a workspace root and waits for the first sweep.
    pub fn initialize(
        &mut self,
        root_uri: &str,
        capabilities: Value,
        options: Value,
    ) -> Result<Value, String> {
        let id = self.next_id();
        self.send_request(
            id,
            "initialize",
            json!({
                "processId": null,
                "capabilities": capabilities,
                "initializationOptions": options,
                "workspaceFolders": [{"uri": root_uri, "name": "workspace"}],
            }),
        )?;
        let result = self.wait_for_response(id, Duration::from_secs(30))?;
        self.notify("initialized", json!({}))?;
        Ok(result)
    }

    /// Queries `seal/status`.
    pub fn status(&mut self) -> Result<Value, String> {
        let response = self.request("seal/status", json!({}))?;
        response
            .get("result")
            .cloned()
            .ok_or_else(|| format!("status failed: {response}"))
    }

    /// Waits until background sweeps, diagnostics, and worker queues are idle.
    pub fn wait_for_sweep(&mut self, timeout: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let status = self.status()?;
            if status_idle(&status) {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(format!("background work did not settle: {status}"));
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// Sends a graceful shutdown and waits for the process to exit.
    pub fn finish(mut self) -> Result<(), String> {
        let id = self.next_id();
        let _ = self.send_request(id, "shutdown", json!(null));
        let _ = self.wait_for_response(id, Duration::from_secs(10));
        let _ = self.notify("exit", json!(null));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
                Ok(None) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return Err("the server did not exit after shutdown".to_owned());
                }
                Err(error) => return Err(format!("waiting for the server failed: {error}")),
            }
        }
    }
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Returns whether a status payload reports no queued or active work.
pub fn status_idle(status: &Value) -> bool {
    let sweep = status["sweepRemaining"].as_u64().unwrap_or(1);
    let pending = status["pendingDiagnostics"].as_u64().unwrap_or(1);
    let header = status["background"]["headerPassRunning"]
        .as_bool()
        .unwrap_or(true);
    let running = status["background"]["runningDiagnostics"]
        .as_u64()
        .unwrap_or(1);
    let active = status["metrics"]["gauges"]["activeTasks"]
        .as_u64()
        .unwrap_or(1);
    let queues = ["queueLatency", "queueNormal", "queueBackground"]
        .iter()
        .all(|name| {
            status["metrics"]["gauges"][*name]
                .as_u64()
                .is_some_and(|depth| depth == 0)
        });
    sweep == 0 && pending == 0 && !header && running == 0 && active == 0 && queues
}

fn resolve_server(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("SEAL_LSP_BIN") {
        return Ok(PathBuf::from(path));
    }
    let current = std::env::current_exe()
        .map_err(|error| format!("could not resolve the current executable: {error}"))?;
    let sibling = current
        .parent()
        .map(|parent| parent.join("seal-lsp"))
        .ok_or_else(|| "the current executable has no parent directory".to_owned())?;
    if sibling.is_file() {
        return Ok(sibling);
    }
    Err(format!(
        "could not find `seal-lsp` next to `{}`; pass --server or set SEAL_LSP_BIN",
        current.display()
    ))
}

/// Reads process resident memory and thread count from `/proc`.
pub fn process_rss_and_threads(pid: u32) -> (u64, u64) {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
        return (0, 0);
    };
    let mut rss = 0;
    let mut threads = 0;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse::<u64>().unwrap_or(0);
        }
    }
    (rss, threads)
}

fn read_frames(mut stream: impl Read, sender: mpsc::Sender<Value>) {
    let mut reader = BufReader::new(&mut stream);
    loop {
        let mut length = None;
        loop {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap_or(0);
            if read == 0 {
                return;
            }
            let header = line.trim_end_matches(['\r', '\n']);
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse::<usize>().ok();
                }
            }
        }
        let Some(length) = length else {
            return;
        };
        let mut body = vec![0u8; length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        let Ok(message) = serde_json::from_slice(&body) else {
            return;
        };
        if sender.send(message).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::status_idle;

    #[test]
    fn idle_status_requires_all_queues_and_sweeps_empty() {
        let idle = json!({
            "sweepRemaining": 0,
            "pendingDiagnostics": 0,
            "background": {"headerPassRunning": false, "runningDiagnostics": 0},
            "metrics": {"gauges": {
                "activeTasks": 0,
                "queueLatency": 0,
                "queueNormal": 0,
                "queueBackground": 0
            }}
        });
        assert!(status_idle(&idle));
        let busy = json!({
            "sweepRemaining": 0,
            "pendingDiagnostics": 0,
            "background": {"headerPassRunning": false, "runningDiagnostics": 0},
            "metrics": {"gauges": {
                "activeTasks": 1,
                "queueLatency": 0,
                "queueNormal": 0,
                "queueBackground": 0
            }}
        });
        assert!(!status_idle(&busy));
    }
}
