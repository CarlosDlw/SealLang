//! Process-level scenarios: stalled clients and checker timeouts.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Options, Scenario, sample};
use crate::client::{StdioClient, process_rss_and_threads};
use crate::fixture::{Fixture, functions_source};
use crate::measure::MetricsData;

/// Runs one process-level scenario sample.
pub(super) fn run_sample(
    scenario: Scenario,
    index: usize,
    options: &Options,
) -> Result<super::Sample, String> {
    match scenario {
        Scenario::StalledClient => run_stalled_client(index, options),
        Scenario::CheckerTimeoutGrandchild => run_checker_timeout(index, options),
        _ => Err(format!(
            "scenario `{}` is not a process scenario",
            scenario.name()
        )),
    }
}

struct ManualClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl ManualClient {
    fn start(options: &Options) -> Result<Self, String> {
        let binary = resolve_binary(options)?;
        let mut command = Command::new(binary);
        command
            .arg("--stdio")
            .arg("--log-level")
            .arg("off")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if options.deterministic {
            command.arg("--threads").arg("1");
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start seal-lsp: {error}"))?;
        let stdin = child.stdin.take().ok_or("no child stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("no child stdout")?);
        Ok(Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let body = serde_json::to_string(message).map_err(|error| error.to_string())?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
            .map_err(|error| error.to_string())?;
        self.stdin.flush().map_err(|error| error.to_string())
    }

    fn read_message(&mut self) -> Result<Value, String> {
        let mut length = None;
        loop {
            let mut line = String::new();
            let read = self
                .stdout
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                return Err("server closed stdout".to_owned());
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
        let length = length.ok_or("missing Content-Length")?;
        let mut body = vec![0u8; length];
        self.stdout
            .read_exact(&mut body)
            .map_err(|error| error.to_string())?;
        serde_json::from_slice(&body).map_err(|error| error.to_string())
    }
}

impl Drop for ManualClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn resolve_binary(options: &Options) -> Result<std::path::PathBuf, String> {
    if let Some(path) = &options.server {
        return Ok(path.clone());
    }
    if let Some(path) = std::env::var_os("SEAL_LSP_BIN") {
        return Ok(std::path::PathBuf::from(path));
    }
    let current = std::env::current_exe().map_err(|error| error.to_string())?;
    let sibling = current
        .parent()
        .map(|parent| parent.join("seal-lsp"))
        .ok_or("no executable parent")?;
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err("could not find seal-lsp next to the bench binary".to_owned())
    }
}

fn run_stalled_client(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = functions_source(3_000);
    let fixture = Fixture::workspace("stalled", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = ManualClient::start(options)?;
    let initialize_id = client.next_id;
    client.next_id += 1;
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": initialize_id,
        "method": "initialize",
        "params": {
            "processId": null,
            "capabilities": {"general": {"positionEncodings": ["utf-8"]}},
            "initializationOptions": null,
            "workspaceFolders": [{"uri": fixture.root_uri(), "name": "workspace"}]
        }
    }))?;
    let response = client.read_message()?;
    if response.get("error").is_some() {
        return Err(format!("initialize failed: {response}"));
    }
    client.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
    client.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": uri,
            "languageId": "seal",
            "version": 1,
            "text": text
        }}
    }))?;
    let pid = client.child.id();
    let flood = 100usize;
    let started = Instant::now();
    for _ in 0..flood {
        let id = client.next_id;
        client.next_id += 1;
        client.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/semanticTokens/full",
            "params": {"textDocument": {"uri": uri}}
        }))?;
    }
    let mut max_rss = 0;
    let mut threads = 0;
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(20));
        let (rss, count) = process_rss_and_threads(pid);
        max_rss = max_rss.max(rss);
        threads = threads.max(count);
    }
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let metrics = MetricsData {
        rss_kb: max_rss,
        ..MetricsData::default()
    };
    Ok(sample(
        Scenario::StalledClient,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(json!({
            "flood": flood,
            "stalledMs": 200,
            "rssKbPeak": max_rss,
            "threads": threads
        })),
    ))
}

#[cfg(unix)]
fn run_checker_timeout(index: usize, options: &Options) -> Result<super::Sample, String> {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::workspace(
        "checker-timeout",
        "src/main.sl",
        "func main() -> i32 { 0 }\n",
    );
    let script_path = fixture.path("checker.sh");
    let pid_path = fixture.path("grandchild.pid");
    let script = format!(
        "#!/bin/sh\nsleep 30 &\nchild=$!\necho \"$child\" > \"{}\"\nwait \"$child\"\n",
        pid_path.display()
    );
    std::fs::write(&script_path, script).map_err(|error| error.to_string())?;
    let mut permissions = std::fs::metadata(&script_path)
        .map_err(|error| error.to_string())?
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script_path, permissions).map_err(|error| error.to_string())?;

    let uri = fixture.uri("src/main.sl");
    let mut client = StdioClient::start(options.server.as_deref(), options.deterministic, &[])?;
    let initialize = client.initialize(
        &fixture.root_uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!({"seal": {"check": {
            "onSave": "analysis",
            "path": script_path.display().to_string(),
            "timeoutSeconds": 1
        }}}),
    )?;
    if initialize.get("error").is_some() {
        return Err(format!("initialize failed: {initialize}"));
    }
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument": {
            "uri": uri,
            "languageId": "seal",
            "version": 1,
            "text": "func main() -> i32 { 0 }\n"
        }}),
    )?;
    client.wait_for_sweep(Duration::from_secs(30))?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": uri}}),
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut status = client.status()?;
    loop {
        let error = status["checker"]["lastError"].as_str().unwrap_or_default();
        if error.contains("timed out") {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!("checker timeout was not reported: {status}"));
        }
        thread::sleep(Duration::from_millis(5));
        status = client.status()?;
    }
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let now = MetricsData::from_status(&status);
    let metrics = now.delta_since(&before);
    let grandchild = std::fs::read_to_string(&pid_path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok());
    let alive =
        grandchild.is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
    if let Some(pid) = grandchild {
        let _ = Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let (rss, _) = process_rss_and_threads(client.pid());
    let mut metrics = metrics;
    if rss > 0 {
        metrics.rss_kb = rss;
    }
    client.finish()?;
    Ok(sample(
        Scenario::CheckerTimeoutGrandchild,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(json!({
            "grandchildPid": grandchild,
            "grandchildAliveAfterTimeout": alive,
            "timeoutMs": 1_000
        })),
    ))
}

#[cfg(not(unix))]
fn run_checker_timeout(_index: usize, _options: &Options) -> Result<super::Sample, String> {
    Err("checker timeout scenario requires a Unix host".to_owned())
}
