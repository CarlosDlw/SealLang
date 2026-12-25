//! End-to-end tests that speak the protocol to the real binary.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const URI: &str = "file:///ws/main.sl";

/// Serializes the large-payload tests so they do not starve timing tests.
static HEAVY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    buffered: Vec<Value>,
    reader: Option<JoinHandle<()>>,
}

impl Client {
    fn start() -> Self {
        Self::start_with_env(&[])
    }

    fn start_with_env(envs: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_seal-lsp"))
            .arg("--stdio")
            .arg("--log-level")
            .arg("off")
            .env("SEAL_LSP_TEST_DEADLINE_SCALE", "20")
            // The suite runs many server processes in parallel on every CI
            // core. A 1 s shutdown join can miss its deadline while threads
            // wait for CPU even when every actor is already stopping. Explicit
            // envs override this default for shutdown-failure tests.
            .env("SEAL_LSP_TEST_JOIN_TIMEOUT_MS", "5000")
            .envs(envs.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server binary starts");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (sender, messages) = mpsc::channel();
        let reader = thread::spawn(move || read_frames(stdout, sender));
        Self {
            child,
            stdin,
            messages,
            buffered: Vec::new(),
            reader: Some(reader),
        }
    }

    fn send(&mut self, message: Value) {
        self.send_raw(&serde_json::to_string(&message).expect("message serializes"));
    }

    fn send_raw(&mut self, body: &str) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).expect("headers write");
        self.stdin.write_all(body.as_bytes()).expect("body writes");
        self.stdin.flush().expect("the message is flushed");
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.wait_for(|message| message.get("id") == Some(&json!(id)))
    }

    fn wait_for(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        if let Some(position) = self.buffered.iter().position(&predicate) {
            return self.buffered.remove(position);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let message = self
                .messages
                .recv_timeout(remaining)
                .expect("the server answers before the deadline");
            if predicate(&message) {
                return message;
            }
            self.buffered.push(message);
        }
    }

    fn initialize(&mut self, id: i64) -> Value {
        self.initialize_at(id, "file:///ws")
    }

    fn initialize_at(&mut self, id: i64, root: &str) -> Value {
        self.initialize_with_options(id, root, json!(null))
    }

    fn initialize_with_options(&mut self, id: i64, root: &str, options: Value) -> Value {
        self.initialize_with_capabilities(
            id,
            root,
            json!({"general": {"positionEncodings": ["utf-8"]}}),
            options,
        )
    }

    fn initialize_with_capabilities(
        &mut self,
        id: i64,
        root: &str,
        capabilities: Value,
        options: Value,
    ) -> Value {
        self.request(
            id,
            "initialize",
            json!({
                "processId": null,
                "capabilities": capabilities,
                "initializationOptions": options,
                "workspaceFolders": [{"uri": root, "name": "workspace"}],
            }),
        )
    }

    /// Fails if a matching message arrives within `window`.
    fn assert_no_match(&mut self, window: Duration, predicate: impl Fn(&Value) -> bool) {
        for message in &self.buffered {
            assert!(!predicate(message), "unexpected message: {message}");
        }
        let deadline = Instant::now() + window;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.messages.recv_timeout(remaining) {
                Ok(message) => assert!(!predicate(&message), "unexpected message: {message}"),
                Err(mpsc::RecvTimeoutError::Timeout) => return,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn wait_exit(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().expect("the child is waited") {
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                return status.code();
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                panic!("the server did not exit after `exit`");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

/// A temporary workspace directory that removes itself.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-lsp-{name}-{}-{}",
            std::process::id(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("the scratch directory is created");
        Self { root }
    }

    fn file(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the parent is created");
        }
        std::fs::write(path, text).expect("the file is written");
    }

    fn uri(&self) -> String {
        format!("file://{}", self.root.display())
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn read_frames(stream: impl Read, sender: Sender<Value>) {
    let mut reader = BufReader::new(stream);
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
            if let Some(value) = header.strip_prefix("Content-Length:") {
                length = value.trim().parse::<usize>().ok();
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

#[test]
fn serves_symbols_diagnostics_and_status_over_stdio() {
    let mut client = Client::start();
    let initialize = client.initialize(1);
    let capabilities = &initialize["result"]["capabilities"];
    assert_eq!(capabilities["positionEncoding"], "utf-8");
    assert_eq!(capabilities["documentSymbolProvider"], true);
    assert_eq!(capabilities["foldingRangeProvider"], true);
    assert_eq!(capabilities["selectionRangeProvider"], true);
    assert_eq!(capabilities["textDocumentSync"]["change"], 2);
    assert_eq!(initialize["result"]["serverInfo"]["name"], "seal-lsp");

    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "struct Point { x: i32 }\nfunc calculate(",
            }
        }),
    );

    let symbols = client.request(
        2,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": URI}}),
    );
    let symbols = symbols["result"].as_array().expect("an array of symbols");
    assert_eq!(symbols.len(), 2);
    assert_eq!(symbols[0]["name"], "Point");
    assert_eq!(symbols[0]["kind"], 23);
    assert_eq!(symbols[1]["name"], "calculate");
    let selection = &symbols[1]["selectionRange"];
    assert!(selection["start"]["line"].as_u64().is_some());

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics" && message["params"]["version"] == 1
    });
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .expect("an array of diagnostics");
    assert!(!diagnostics.is_empty());
    assert_eq!(diagnostics[0]["source"], "seal");
    assert_eq!(diagnostics[0]["severity"], 1);
    assert!(
        diagnostics[0]["code"]
            .as_str()
            .is_some_and(|code| code.starts_with('E'))
    );

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": "func fixed() {}\n"}],
        }),
    );
    let symbols = client.request(
        3,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": URI}}),
    );
    let symbols = symbols["result"].as_array().expect("an array of symbols");
    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0]["name"], "fixed");

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics" && message["params"]["version"] == 2
    });
    assert!(
        published["params"]["diagnostics"]
            .as_array()
            .expect("an array of diagnostics")
            .is_empty()
    );

    let status = client.request(4, "seal/status", json!({}));
    let status = &status["result"];
    assert_eq!(status["encoding"], "utf-8");
    assert_eq!(status["openDocuments"], 1);
    assert_eq!(status["roots"][0]["path"], "/ws");
    assert!(status["revision"].as_u64().expect("revision") >= 2);

    let shutdown = client.request(5, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn navigation_follows_an_import_and_hovers_it() {
    let scratch = Scratch::new("navigation");
    scratch.file(
        "app.sl",
        "module app;\n/// A point.\npublic struct Point { x: i32 }\n",
    );
    scratch.file("main.sl", "use app::Point;\nfunc main() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    let initialize = client.initialize_at(1, &scratch.uri());
    let capabilities = &initialize["result"]["capabilities"];
    assert_eq!(capabilities["definitionProvider"], json!(true));
    assert_eq!(capabilities["declarationProvider"], json!(true));
    assert_eq!(capabilities["typeDefinitionProvider"], json!(true));
    assert_eq!(capabilities["hoverProvider"], json!(true));
    client.notify("initialized", json!({}));

    // `Point` in `use app::Point;` is at line 0, character 9.
    let position = json!({ "line": 0, "character": 9 });

    for (id, method) in [
        (2, "textDocument/definition"),
        (3, "textDocument/declaration"),
        (4, "textDocument/typeDefinition"),
    ] {
        let response = client.request(
            id,
            method,
            json!({
                "textDocument": {"uri": main_uri},
                "position": position.clone(),
            }),
        );
        let location = &response["result"];
        let uri = location["uri"].as_str().expect("a location URI");
        assert!(uri.ends_with("/app.sl"), "{method}: {location}");
        assert_eq!(
            location["range"]["start"]["line"], 2,
            "{method}: {location}"
        );
    }

    let hover = client.request(
        5,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": position.clone(),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown contents");
    assert!(value.contains("use app::Point"), "{value}");
    assert!(value.contains("A point."), "{value}");
    assert!(value.contains("**Kind:** import"), "{value}");
    assert!(value.contains("**Resolution:** resolved"), "{value}");
    assert!(!value.contains("command:"), "{value}");
    assert_eq!(hover["result"]["range"]["start"]["line"], 0);

    let unanswered = client.request(
        6,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 1, "character": 0},
        }),
    );
    assert!(unanswered["result"].is_null(), "{unanswered}");

    let shutdown = client.request(7, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn hover_actions_follow_client_support() {
    let scratch = Scratch::new("hover-actions");
    scratch.file("main.sl", "module app;\nfunc main() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "window": {"showDocument": {"support": true}},
            "textDocument": {"hover": {"contentFormat": ["markdown"]}}
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));

    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 1, "character": 5},
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown contents");
    assert!(value.contains("**Actions:**"), "{value}");
    assert!(
        value.contains("[Go to definition](command:seal.showLocation?"),
        "{value}"
    );
    assert!(value.contains("character%22%3A5"), "{value}");

    let status = client.request(3, "seal/status", json!({}));
    assert_eq!(status["result"]["hover"]["actionsSupported"], true);
    assert_eq!(status["result"]["hover"]["actions"], 1, "{status}");

    let shutdown = client.request(4, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn huge_hover_payloads_stay_under_the_cap_and_keep_tokens_valid() {
    let _heavy = HEAVY_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new("hover-huge");
    let mut text = String::from("module app;\n");
    let line = format!("/// {}\n", "documentation ".repeat(600));
    for _ in 0..15 {
        text.push_str(&line);
    }
    text.push_str("func main() {}\n");
    scratch.file("main.sl", &text);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_HOVER_DEADLINE_MS", "5000")]);
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"hover": {"contentFormat": ["markdown"]}}
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));

    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 16, "character": 5},
        }),
    );
    assert!(hover.get("error").is_none(), "{hover}");
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown contents");
    assert!(
        value.len() <= 100 * 1024,
        "the hover payload must stay under its cap: {}",
        value.len()
    );
    assert!(value.contains("hover truncated"), "{value}");
    assert!(value.contains("main"), "{value}");

    let tokens = client.request(
        3,
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert!(tokens.get("error").is_none(), "{tokens}");
    let data = tokens["result"]["data"]
        .as_array()
        .expect("semantic token data");
    assert!(!data.is_empty());
    assert_eq!(data.len() % 5, 0);

    let status = client.request(4, "seal/status", json!({}));
    assert!(
        status["result"]["hover"]["truncations"]
            .as_u64()
            .expect("hover truncations")
            >= 1,
        "{status}"
    );

    let shutdown = client.request(5, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn hover_negotiates_plaintext_and_reports_status() {
    let scratch = Scratch::new("hover-formats");
    scratch.file("main.sl", "module app;\nfunc main() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"hover": {"contentFormat": ["plaintext"]}}
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 1, "character": 0},
        }),
    );
    assert_eq!(hover["result"]["contents"]["kind"], "plaintext");
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .expect("plaintext contents");
    assert!(value.contains("Kind: keyword"), "{value}");
    assert!(!value.contains("**Kind:**"), "{value}");

    let punctuation = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 0, "character": 10},
        }),
    );
    assert!(punctuation["result"].is_null(), "{punctuation}");

    let status = client.request(4, "seal/status", json!({}));
    assert_eq!(status["result"]["hover"]["requests"], 2, "{status}");
    assert_eq!(status["result"]["hover"]["markdown"], false, "{status}");
    assert_eq!(
        status["result"]["hover"]["deadlineExpired"], false,
        "{status}"
    );
    assert!(
        status["result"]["hover"]["cacheHits"]
            .as_u64()
            .is_some_and(|hits| hits >= 1),
        "{status}"
    );
    assert!(
        status["result"]["semanticCache"]["files"]
            .as_u64()
            .is_some_and(|files| files >= 1),
        "{status}"
    );
    assert!(
        status["result"]["semanticCache"]["bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "{status}"
    );

    let shutdown = client.request(5, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn initialization_loads_the_workspace_sources() {
    let scratch = Scratch::new("workspace");
    scratch.file("main.sl", "module app;\nfunc main() {}\n");
    scratch.file("util.sl", "module app::util;\npublic func helper() {}\n");
    scratch.file("notes.txt", "not a source");

    let package_name = scratch
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .expect("the scratch directory has a name");
    let mut client = Client::start();
    let initialize = client.initialize_at(1, &scratch.uri());
    assert!(initialize["result"]["capabilities"].is_object());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let status = client.request(2, "seal/status", json!({}));
    let status = &status["result"];
    assert_eq!(status["primaryPackage"], package_name, "{status}");
    assert_eq!(status["primaryFiles"], 2, "{status}");
    assert_eq!(
        status["roots"][0]["path"],
        scratch.root.to_str().expect("UTF-8 path")
    );

    // A file created during the session enters the model on save: opening it
    // registers it in the VFS, and the save makes the disk scan see it.
    let later = scratch.path("later.sl");
    let later_uri = format!("file://{}", later.display());
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": later_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func later() {}\n",
            }
        }),
    );
    scratch.file("later.sl", "func later() {}\n");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": later_uri}}),
    );
    wait_for_sweep(&mut client);
    let status = client.request(3, "seal/status", json!({}));
    assert_eq!(status["result"]["primaryFiles"], 3, "{status}");

    let shutdown = client.request(4, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_slow_loader_does_not_delay_initialize_and_serves_the_last_project_while_reloading() {
    let scratch = Scratch::new("slow-load");
    scratch.file("main.sl", "func main() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");
    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_LOADER_DELAY_MS", "1000")]);

    let started = Instant::now();
    let initialize = client.initialize_at(1, &scratch.uri());
    assert!(
        initialize["result"]["capabilities"].is_object(),
        "{initialize}"
    );
    client.notify("initialized", json!({}));
    let loading = client.request(2, "seal/status", json!({}));
    assert_eq!(loading["result"]["loader"]["loading"], true, "{loading}");
    assert_eq!(loading["result"]["primaryFiles"], 0, "{loading}");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "initialize waited for the loader: {:?}",
        started.elapsed()
    );

    wait_for_sweep(&mut client);
    let loaded = client.request(3, "seal/status", json!({}));
    assert_eq!(loaded["result"]["primaryFiles"], 1, "{loaded}");
    let total_files = loaded["result"]["projectFiles"]
        .as_u64()
        .expect("project file count");
    assert_eq!(loaded["result"]["roots"][0]["state"], "ready", "{loaded}");

    scratch.file("extra.sl", "func extra() {}\n");
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "seal/reloadProject",
        "params": null,
    }));
    let during = client.request(5, "seal/status", json!({}));
    assert_eq!(during["result"]["loader"]["loading"], true, "{during}");
    assert_eq!(during["result"]["primaryFiles"], 1, "{during}");
    assert_eq!(during["result"]["projectFiles"], total_files, "{during}");

    let symbols_started = Instant::now();
    let symbols = client.request(
        6,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert!(
        symbols_started.elapsed() < Duration::from_millis(700),
        "a reload blocked an unrelated request: {:?}",
        symbols_started.elapsed()
    );
    let names: Vec<&str> = symbols["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .filter_map(|symbol| symbol["name"].as_str())
        .collect();
    assert_eq!(names, vec!["main"], "{symbols}");

    let reloaded = client.wait_for(|message| message.get("id") == Some(&json!(4)));
    assert_eq!(reloaded["result"]["files"], total_files + 1, "{reloaded}");
    wait_for_sweep(&mut client);
    let status = client.request(7, "seal/status", json!({}));
    assert_eq!(status["result"]["primaryFiles"], 2, "{status}");
    assert_eq!(status["result"]["loader"]["loading"], false, "{status}");
    finish(&mut client, 8);
}

#[test]
fn a_superseded_load_generation_is_discarded_and_reload_waiters_share_the_latest_install() {
    let scratch = Scratch::new("stale-load");
    scratch.file("main.sl", "func main() {}\n");
    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_LOADER_DELAY_MS", "700")]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    scratch.file("extra.sl", "func extra() {}\n");
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "seal/reloadProject",
        "params": null,
    }));
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "seal/status",
        "params": {},
    }));
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "seal/reloadProject",
        "params": null,
    }));
    let during = client.wait_for(|message| message.get("id") == Some(&json!(3)));
    assert_eq!(during["result"]["loader"]["loading"], true, "{during}");
    assert_eq!(during["result"]["primaryFiles"], 1, "{during}");
    let total_files = during["result"]["projectFiles"]
        .as_u64()
        .expect("project file count");

    let first = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    let second = client.wait_for(|message| message.get("id") == Some(&json!(4)));
    assert_eq!(first["result"]["files"], total_files + 1, "{first}");
    assert_eq!(second["result"]["files"], total_files + 1, "{second}");
    wait_for_sweep(&mut client);

    let status = client.request(5, "seal/status", json!({}));
    let loader = &status["result"]["loader"];
    assert!(
        loader["stale"].as_u64().is_some_and(|count| count >= 1),
        "{status}"
    );
    assert!(
        loader["installed"].as_u64().is_some_and(|count| count >= 2),
        "{status}"
    );
    assert_eq!(status["result"]["primaryFiles"], 2, "{status}");
    assert_eq!(status["result"]["roots"][0]["state"], "ready", "{status}");
    finish(&mut client, 6);
}

#[test]
fn a_failed_loader_load_answers_deferred_requests_and_marks_roots_failed() {
    let scratch = Scratch::new("failed-load");
    scratch.file("main.sl", "func main() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");
    let mut client = Client::start_with_env(&[
        ("SEAL_LSP_TEST_LOADER_DELAY_MS", "400"),
        ("SEAL_LSP_TEST_LOADER_FAIL", "simulated loader failure"),
    ]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/documentSymbol",
        "params": {"textDocument": {"uri": main_uri}},
    }));
    let during = client.request(3, "seal/status", json!({}));
    assert_eq!(during["result"]["loader"]["loading"], true, "{during}");
    assert_eq!(during["result"]["primaryFiles"], 0, "{during}");

    let deferred = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    assert!(
        deferred["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("simulated loader failure")),
        "{deferred}"
    );
    let status = client.request(4, "seal/status", json!({}));
    assert_eq!(status["result"]["loader"]["loading"], false, "{status}");
    assert_eq!(status["result"]["loader"]["failures"], 1, "{status}");
    assert_eq!(status["result"]["roots"][0]["state"], "failed", "{status}");
    finish(&mut client, 5);
}

#[test]
fn a_slow_save_read_does_not_block_other_requests() {
    let scratch = Scratch::new("slow-save");
    scratch.file("main.sl", "func main() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");
    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_LOADER_READ_DELAY_MS", "900")]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let started = Instant::now();
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let during = client.request(2, "seal/status", json!({}));
    assert_eq!(during["result"]["loader"]["queuedReads"], 1, "{during}");
    let symbols = client.request(
        3,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let names: Vec<&str> = symbols["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .filter_map(|symbol| symbol["name"].as_str())
        .collect();
    assert_eq!(names, vec!["main"], "{symbols}");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "the save read blocked the dispatcher: {:?}",
        started.elapsed()
    );
    wait_for_sweep(&mut client);
    let settled = client.request(4, "seal/status", json!({}));
    assert_eq!(settled["result"]["loader"]["queuedReads"], 0, "{settled}");
    finish(&mut client, 5);
}

#[test]
fn the_initial_sweep_publishes_closed_file_header_diagnostics() {
    let scratch = Scratch::new("sweep");
    scratch.file("app.sl", "module app;\npublic struct Point { x: i32 }\n");
    scratch.file("main.sl", "module main;\nuse app::Missing;\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    assert_eq!(published["params"]["version"], Value::Null);

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_header_change_publishes_for_another_file() {
    let scratch = Scratch::new("header");
    scratch.file("app.sl", "module app;\npublic struct Point { x: i32 }\n");
    scratch.file(
        "main.sl",
        "module main;\nuse app::Point;\nfunc keep(p: Point) {}\n",
    );
    let app_uri = format!("file://{}", scratch.path("app.sl").display());
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": app_uri,
                "languageId": "seal",
                "version": 1,
                "text": "module app;\npublic struct Point { x: i32 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": app_uri, "version": 2},
            "contentChanges": [{"text": "module app;\n"}],
        }),
    );

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    assert_eq!(published["params"]["version"], Value::Null);

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn closing_a_document_clears_its_published_list() {
    let scratch = Scratch::new("close");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func broken(\n",
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });

    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let cleared = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    assert_eq!(cleared["params"]["diagnostics"], json!([]));

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn the_configuration_can_disable_diagnostics() {
    let scratch = Scratch::new("disabled");
    scratch.file("main.sl", "func broken(\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"diagnostics": {"enable": false}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func broken(\n",
            }
        }),
    );
    client.assert_no_match(Duration::from_millis(600), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
    });

    let status = client.request(2, "seal/status", json!({}));
    assert_eq!(status["result"]["diagnostics"]["enable"], false);

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_superseded_version_is_never_published() {
    let scratch = Scratch::new("stale");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func broken(\n",
            }
        }),
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": "func still_broken(\n"}],
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 2
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    client.assert_no_match(Duration::from_millis(400), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn disabling_diagnostics_at_runtime_clears_published_lists() {
    let scratch = Scratch::new("runtime-disable");
    scratch.file("main.sl", "module main;\nfunc disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "module main;\nuse app::Missing;\nfunc first() {}\n",
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"diagnostics": {"enable": false}}}}),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    let status = client.request(2, "seal/status", json!({}));
    assert_eq!(status["result"]["diagnostics"]["enable"], false);
    assert_eq!(status["result"]["publishedFiles"], 0);

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn reloading_the_workspace_clears_the_old_lists() {
    let scratch = Scratch::new("reload");
    scratch.file("main.sl", "module main;\nuse app::Missing;\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    let (full, next) = request_tokens(&mut client, &main_uri, 2);
    let old_result_id = full["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();

    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({
            "event": {
                "added": [],
                "removed": [{"uri": scratch.uri(), "name": "workspace"}],
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    let status = client.request(next, "seal/status", json!({}));
    assert_eq!(status["result"]["roots"], json!([]));
    assert_eq!(status["result"]["semanticTokens"]["cachedFiles"], 0);
    let (reloaded, next) = request_token_delta(&mut client, &main_uri, &old_result_id, next + 1);
    assert!(reloaded["result"]["data"].is_array(), "{reloaded}");
    assert!(reloaded["result"].get("edits").is_none(), "{reloaded}");

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn an_identical_list_is_not_published_again() {
    let scratch = Scratch::new("duplicate");
    scratch.file("main.sl", "module main;\nfunc disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "module main;\nuse app::Missing;\nfunc first() {}\n",
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{
                "text": "module main;\nuse app::Missing;\nfunc second() {}\n"
            }],
        }),
    );
    client.assert_no_match(Duration::from_millis(700), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 2
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn opening_a_file_publishes_its_body_error() {
    let scratch = Scratch::new("body");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func broken() -> i32 {\n  let value: i32 = true;\n  value\n}\n",
            }
        }),
    );

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    assert!(
        published["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|diagnostic| diagnostic["code"] == "E3001")
    );

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": "func fixed() -> i32 { 0 }\n"}],
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 2
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn shorthand_field_initializers_resolve_through_the_protocol() {
    const SOURCE: &str = "const LIMIT: i32 = 7;\n\
        struct Point { x: i32, LIMIT: i32 }\n\
        func make(x: i32) -> Point {\n\
          Point { x, LIMIT }\n\
        }\n";
    let scratch = Scratch::new("shorthand-fields");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SOURCE,
            }
        }),
    );

    let shorthand = position_of(SOURCE, "x, LIMIT", 0);
    let definition = client.request(
        2,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(shorthand),
        }),
    );
    assert_eq!(definition["result"]["uri"], json!(main_uri));
    assert_eq!(
        definition["result"]["range"]["start"],
        at(position_of(SOURCE, "x: i32)", 0))
    );
    let hover = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(shorthand),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.to_lowercase().contains("parameter"), "{value}");

    finish(&mut client, 4);
}

#[test]
fn an_integration_test_file_is_analyzed_in_its_target_view() {
    let scratch = Scratch::new("integration-view");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
         version = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/lib.sl", "public func answer() -> i32 { 42 }\n");
    let text =
        "use demo::answer;\n\n@test\nfunc check() {\n  let value: i32 = \"text\";\n  answer()\n}\n";
    scratch.file("tests/check.sl", text);
    let test_uri = format!("file://{}", scratch.path("tests/check.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": test_uri,
                "languageId": "seal",
                "version": 1,
                "text": text,
            }
        }),
    );

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == test_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| !diagnostics.is_empty())
    });
    assert!(
        published["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|diagnostic| diagnostic["code"] == "E3001")
    );

    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": test_uri},
            "position": {"line": 4, "character": 6},
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .expect("the local is described");
    assert!(value.contains("Type:"), "{value}");
    assert!(value.contains("i32"), "{value}");

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_signature_change_refreshes_an_open_document() {
    let scratch = Scratch::new("signature");
    scratch.file("app.sl", "module app;\npublic func value() -> i32 { 0 }\n");
    scratch.file(
        "main.sl",
        "use app::value;\nfunc main() -> i32 { value() }\n",
    );
    let app_uri = format!("file://{}", scratch.path("app.sl").display());
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "use app::value;\nfunc main() -> i32 { value() }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": app_uri,
                "languageId": "seal",
                "version": 1,
                "text": "module app;\npublic func value() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": app_uri, "version": 2},
            "contentChanges": [{
                "text": "module app;\npublic func value() -> bool { true }\n"
            }],
        }),
    );

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    assert!(
        published["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|diagnostic| diagnostic["code"] == "E3001")
    );

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_closed_file_gets_no_body_diagnostics() {
    let scratch = Scratch::new("closed-body");
    scratch.file(
        "main.sl",
        "func broken() -> i32 {\n  let value: i32 = true;\n  value\n}\n",
    );
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.assert_no_match(Duration::from_millis(700), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn rich_diagnostics_publish_related_information_tags_and_helps() {
    let scratch = Scratch::new("rich");
    let source = "module app;\n\
                  func same() {}\n\
                  deprecated(since: \"0.2.0\")\n\
                  func old() {}\n\
                  func main() { old(); }\n";
    scratch.file("app.sl", "module app;\nfunc same() {}\n");
    scratch.file("second.sl", "module app;\n");
    let second_uri = format!("file://{}", scratch.path("second.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": second_uri,
                "languageId": "seal",
                "version": 1,
                "text": source,
            }
        }),
    );
    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == second_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.len() >= 2)
    });
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics");

    let duplicate = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E2083")
        .expect("the duplicate-name error");
    assert!(
        duplicate["message"]
            .as_str()
            .is_some_and(|message| message.contains("give each definition a distinct name")),
        "{duplicate}"
    );
    let related = duplicate["relatedInformation"]
        .as_array()
        .expect("the first definition is a related location");
    assert_eq!(related[0]["location"]["range"]["start"]["line"], 1);

    let deprecated = diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .is_some_and(|message| message.contains("deprecated"))
        })
        .expect("the deprecated-use warning");
    assert_eq!(deprecated["tags"], json!([2]));
    assert!(
        deprecated["relatedInformation"]
            .as_array()
            .is_some_and(|related| !related.is_empty()),
        "{deprecated}"
    );

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn code_actions_return_the_compiler_quick_fix() {
    let scratch = Scratch::new("quickfix");
    scratch.file("app.sl", "module app;\npublic func value() -> i32 { 0 }\n");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "use app::value;\nfunc main() {}\n",
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics.iter().any(|diagnostic| {
                        diagnostic["tags"] == json!([1])
                            && diagnostic["message"]
                                .as_str()
                                .is_some_and(|message| message.contains("never used"))
                    })
                })
    });

    let actions = client.request(
        2,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": main_uri},
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": 0, "character": 20},
            },
            "context": {"diagnostics": []},
        }),
    );
    let actions = actions["result"].as_array().expect("an array of actions");
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["title"], "remove the unused import");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["isPreferred"], true);
    let edit = &actions[0]["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"]["version"], 1);
    assert_eq!(edit["edits"][0]["newText"], "");
    assert_eq!(edit["edits"][0]["range"]["start"]["line"], 0);

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn large_diagnostic_completion_and_code_action_payloads_stay_bounded() {
    let _heavy = HEAVY_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new("payload-budgets");
    let mut app = String::from("module app;\n");
    for index in 0..60 {
        app.push_str(&format!("public func f{index}() -> i32 {{ 0 }}\n"));
    }
    scratch.file("app.sl", &app);
    let mut main = String::new();
    for index in 0..60 {
        main.push_str(&format!("use app::f{index};\n"));
    }
    for _ in 0..12 {
        main.push_str("/// ");
        main.push_str(&"documentation ".repeat(100));
        main.push('\n');
    }
    main.push_str("func giant() -> i32 { 0 }\nfunc main() {\n  let value = g;\n}\n");
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"completion": {"completionItem": {"snippetSupport": true}}}
        }),
        json!({"seal": {"diagnostics": {"maxPerFile": 50}, "completion": {"maxItems": 50}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": main,
            }
        }),
    );
    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| !diagnostics.is_empty())
    });
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    assert!(diagnostics.len() <= 50, "{}", diagnostics.len());
    assert!(
        serde_json::to_string(&published)
            .expect("the publish payload serializes")
            .len()
            <= 2 * 1024 * 1024 + 4 * 1024
    );

    let line_end = main.matches('\n').count() as u32;
    let actions = client.request(
        2,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": main_uri},
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": line_end, "character": 0},
            },
            "context": {"diagnostics": []},
        }),
    );
    let actions = actions["result"].as_array().expect("code actions array");
    assert!(
        actions.len() <= 50,
        "the code-action list stays bounded: {}",
        actions.len()
    );
    assert!(!actions.is_empty());

    let (line, character) = position_of(&main, "= g", 0);
    let completion = request_completion(&mut client, 3, &main_uri, line, character + 3);
    let items = completion["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("completion items: {completion}"));
    let giant = items
        .iter()
        .find(|item| item["label"] == "giant")
        .unwrap_or_else(|| panic!("the giant completion is present: {completion}"));
    if let Some(documentation) = giant.get("documentation") {
        let text = documentation
            .as_str()
            .or_else(|| documentation["value"].as_str())
            .unwrap_or("");
        assert!(
            text.len() <= 8 * 1024,
            "completion docs must be capped: {}",
            text.len()
        );
    }
    assert!(
        serde_json::to_string(&completion)
            .expect("the completion payload serializes")
            .len()
            <= 4 * 1024 * 1024 + 4 * 1024
    );

    let (line, character) = position_of(&main, "= g", 0);
    let empty_prefix = request_completion(&mut client, 4, &main_uri, line, character + 2);
    let labels = completion_labels(&empty_prefix);
    assert!(!labels.is_empty());
    assert!(labels.len() <= 50, "{}", labels.len());

    let tokens = client.request(
        5,
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert!(tokens.get("error").is_none(), "{tokens}");
    let data = tokens["result"]["data"]
        .as_array()
        .expect("semantic token data");
    assert!(!data.is_empty());
    assert_eq!(data.len() % 5, 0);

    let status = client.request(6, "seal/status", json!({}));
    let counters = &status["result"]["metrics"]["counters"];
    assert!(
        counters["completionTruncations"].as_u64().unwrap_or(0) >= 1,
        "{status}"
    );
    assert!(
        counters["diagnosticTruncations"].as_u64().unwrap_or(0) >= 1,
        "{status}"
    );
    finish(&mut client, 7);
}

#[test]
fn pull_diagnostics_report_full_unchanged_changed_and_foreign_ids() {
    let scratch = Scratch::new("pull");
    let broken = "func broken() -> i32 {\n  let value: i32 = true;\n  value\n}\n";
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": broken,
            }
        }),
    );
    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| diagnostics.is_empty())
    });
    let pushed = published["params"]["diagnostics"].clone();

    let first = client.request(
        2,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let first = &first["result"];
    assert_eq!(first["kind"], "full", "{first}");
    assert_eq!(first["items"], pushed);
    let result_id = first["resultId"].as_str().expect("a result id").to_owned();

    let unchanged = client.request(
        3,
        "textDocument/diagnostic",
        json!({
            "textDocument": {"uri": main_uri},
            "previousResultId": result_id,
        }),
    );
    assert_eq!(unchanged["result"]["kind"], "unchanged");
    assert_eq!(unchanged["result"]["resultId"], result_id);

    let foreign = client.request(
        4,
        "textDocument/diagnostic",
        json!({
            "textDocument": {"uri": main_uri},
            "previousResultId": "foreign",
        }),
    );
    assert_eq!(foreign["result"]["kind"], "full");

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": "func main() -> i32 { 0 }\n"}],
        }),
    );
    let changed = client.request(
        5,
        "textDocument/diagnostic",
        json!({
            "textDocument": {"uri": main_uri},
            "previousResultId": result_id,
        }),
    );
    assert_eq!(changed["result"]["kind"], "full");
    assert_eq!(changed["result"]["items"], json!([]));
    assert_ne!(changed["result"]["resultId"], result_id);

    let shutdown = client.request(6, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_pull_capable_client_gets_no_pushes() {
    let scratch = Scratch::new("pull-only");
    let broken = "func broken() -> i32 {\n  let value: i32 = true;\n  value\n}\n";
    scratch.file("main.sl", "func disk() {}\n");
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    let initialize = client.request(
        1,
        "initialize",
        json!({
            "processId": null,
            "capabilities": {
                "general": {"positionEncodings": ["utf-8"]},
                "textDocument": {"diagnostic": {"dynamicRegistration": false}},
            },
            "initializationOptions": null,
            "workspaceFolders": [{"uri": scratch.uri(), "name": "workspace"}],
        }),
    );
    assert!(initialize["result"]["capabilities"]["diagnosticProvider"].is_object());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": broken,
            }
        }),
    );
    client.assert_no_match(Duration::from_millis(600), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
    });
    let status = client.request(2, "seal/status", json!({}));
    assert_eq!(status["result"]["pullDiagnostics"], true);

    let report = client.request(
        3,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert_eq!(report["result"]["kind"], "full");
    let mismatch = report["result"]["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["code"] == "E3001"))
        .unwrap_or_else(|| panic!("an E3001 item: {report}"));
    assert_eq!(
        mismatch["message"], "mismatched types\nexpected `i32`, found `bool`",
        "the message keeps the label that names the two types"
    );

    let shutdown = client.request(4, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
fn write_checker(scratch: &Scratch, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;

    let path = scratch.path("checker.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("checker script");
    let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("executable checker");
    path.display().to_string()
}

#[cfg(unix)]
fn project_scratch(name: &str) -> Scratch {
    let scratch = Scratch::new(name);
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main() -> i32 { 0 }\n");
    scratch
}

#[cfg(unix)]
fn wait_until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(Instant::now() < deadline, "condition was not reached");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn the_checker_publishes_replaces_and_clears_on_save() {
    let scratch = project_scratch("checker-publish");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
code=$(cat "$root/code" 2>/dev/null)
if [ -n "$code" ]; then
  printf '{"schema_version":1,"level":"error","code":"%s","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$code" "$root"
fi
"#,
    );
    scratch.file("code", "E9001");
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["code"] == "E9001"))
    });
    assert_eq!(published["params"]["diagnostics"][0]["source"], "seal");
    assert_eq!(
        published["params"]["diagnostics"][0]["message"], "check failed\nhere",
        "the check record's primary label reaches the editor"
    );

    scratch.file("code", "E9002");
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["code"] == "E9002"))
    });

    let _ = std::fs::remove_file(scratch.path("code"));
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn editing_drops_the_check_source_and_keeps_frontend_diagnostics() {
    let scratch = project_scratch("checker-edit");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
printf '{"schema_version":1,"level":"error","code":"E9001","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$root"
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["code"] == "E9001"))
    });

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": "func main(\n"}],
        }),
    );
    let frontend = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| {
                    !items.is_empty() && items.iter().all(|item| item["code"] != "E9001")
                })
    });
    assert!(
        frontend["params"]["diagnostics"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["code"]
                .as_str()
                .is_some_and(|code| code.starts_with('E')))),
        "{frontend}"
    );

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn pull_diagnostics_accept_usize_max_and_min() {
    let scratch = Scratch::new("usize-associated-constants");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    let source = "func main() -> usize {\n  usize::MAX - usize::MIN\n}\n";
    scratch.file("src/main.sl", source);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let report = client.request(
        2,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let items = report["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the pull request answers items: {report}"));
    assert!(
        items.is_empty(),
        "usize::MAX and usize::MIN resolve on the host target: {report}"
    );
    finish(&mut client, 3);
}

#[cfg(unix)]
#[test]
fn pull_diagnostics_include_the_check_source() {
    let scratch = project_scratch("checker-pull");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
printf '{"schema_version":1,"level":"error","code":"E9001","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$root"
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.request(
        1,
        "initialize",
        json!({
            "processId": null,
            "capabilities": {
                "general": {"positionEncodings": ["utf-8"]},
                "textDocument": {"diagnostic": {"dynamicRegistration": false}},
            },
            "initializationOptions": {"seal": {"check": {"onSave": "analysis", "path": script}}},
            "workspaceFolders": [{"uri": scratch.uri(), "name": "workspace"}],
        }),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let status = client.request(2, "seal/status", json!({}));
        if status["result"]["checker"]["files"] == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the checker result was not stored: {status}"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let report = client.request(
        3,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert!(
        report["result"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["code"] == "E9001")),
        "{report}"
    );
    client.assert_no_match(Duration::from_millis(200), |message| {
        message["method"] == "textDocument/publishDiagnostics"
    });

    let shutdown = client.request(4, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_pull_client_is_asked_to_refresh_after_the_check_finishes() {
    let scratch = project_scratch("checker-refresh");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
printf '{"schema_version":1,"level":"error","code":"E9001","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$root"
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.request(
        1,
        "initialize",
        json!({
            "processId": null,
            "capabilities": {
                "general": {"positionEncodings": ["utf-8"]},
                "textDocument": {"diagnostic": {"dynamicRegistration": false}},
                "workspace": {"diagnostics": {"refreshSupport": true}},
            },
            "initializationOptions": {"seal": {"check": {"onSave": "analysis", "path": script}}},
            "workspaceFolders": [{"uri": scratch.uri(), "name": "workspace"}],
        }),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );

    let refresh = client.wait_for(|message| message["method"] == "workspace/diagnostic/refresh");
    assert!(
        refresh["id"].is_string(),
        "a server request carries its own id: {refresh}"
    );
    client.send(json!({"jsonrpc": "2.0", "id": refresh["id"], "result": null}));
    client.assert_no_match(Duration::from_millis(200), |message| {
        message["method"] == "textDocument/publishDiagnostics"
    });

    let report = client.request(
        4,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": main_uri}}),
    );
    assert!(
        report["result"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["code"] == "E9001")),
        "{report}"
    );

    let shutdown = client.request(5, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_push_client_is_not_asked_to_refresh() {
    let scratch = project_scratch("checker-no-refresh");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
printf '{"schema_version":1,"level":"error","code":"E9001","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$root"
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.request(
        1,
        "initialize",
        json!({
            "processId": null,
            "capabilities": {
                "general": {"positionEncodings": ["utf-8"]},
                "workspace": {"diagnostics": {"refreshSupport": true}},
            },
            "initializationOptions": {"seal": {"check": {"onSave": "analysis", "path": script}}},
            "workspaceFolders": [{"uri": scratch.uri(), "name": "workspace"}],
        }),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );

    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["code"] == "E9001"))
    });
    assert!(published["params"]["diagnostics"].is_array(), "{published}");
    client.assert_no_match(Duration::from_millis(300), |message| {
        message["method"] == "workspace/diagnostic/refresh"
    });

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn the_checker_status_is_pushed_when_a_run_starts_and_finishes() {
    let scratch = project_scratch("checker-status");
    let script = write_checker(
        &scratch,
        r#"root=$(dirname "$0")
sleep 0.2
printf '{"schema_version":1,"level":"error","code":"E9001","message":"check failed","labels":[{"file":"%s/src/main.sl","byte_start":0,"byte_end":6,"is_primary":true,"label":"here"}]}\n' "$root"
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );

    let idle = client.wait_for(|message| message["method"] == "seal/checkStatus");
    assert_eq!(idle["params"]["mode"], "analysis");
    assert_eq!(idle["params"]["running"], false);

    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let running = client.wait_for(|message| {
        message["method"] == "seal/checkStatus" && message["params"]["running"] == true
    });
    assert_eq!(running["params"]["mode"], "analysis");

    let finished = client.wait_for(|message| {
        message["method"] == "seal/checkStatus"
            && message["params"]["running"] == false
            && message["params"]["diagnostics"] == 1
    });
    assert_eq!(finished["params"]["files"], 1);
    assert!(
        finished["params"]["lastDurationMs"].as_u64().is_some(),
        "{finished}"
    );
    assert!(finished["params"]["lastError"].is_null(), "{finished}");

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_checker_timeout_is_reported_without_clearing_frontend_diagnostics() {
    let scratch = project_scratch("checker-timeout");
    let script = write_checker(&scratch, "exec sleep 30\n");
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script, "timeoutSeconds": 1}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main(\n",
            }
        }),
    );
    client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
    });
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let status = client.request(2, "seal/status", json!({}));
        let error = status["result"]["checker"]["lastError"]
            .as_str()
            .unwrap_or_default();
        if error.contains("timed out") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the timeout was not reported: {status}"
        );
        thread::sleep(Duration::from_millis(100));
    }
    client.assert_no_match(Duration::from_millis(300), |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_missing_checker_binary_is_reported_without_stopping_the_server() {
    let scratch = project_scratch("checker-missing");
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());
    let missing = scratch.path("does-not-exist/seal");

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": missing.display().to_string()}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = client.request(2, "seal/status", json!({}));
        let error = status["result"]["checker"]["lastError"]
            .as_str()
            .unwrap_or_default();
        if error.contains("could not start the checker") {
            assert_eq!(status["result"]["checker"]["running"], false);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the missing checker was not reported: {status}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn shutdown_kills_the_running_checker() {
    let scratch = project_scratch("checker-shutdown");
    let script = write_checker(
        &scratch,
        "echo $$ > \"$(dirname \"$0\")/pid\"\nexec sleep 30\n",
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    wait_until(|| scratch.path("pid").is_file());
    let pid = std::fs::read_to_string(scratch.path("pid")).expect("pid file");
    let pid = pid.trim().to_owned();

    let shutdown = client.request(2, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    let alive = Command::new("kill")
        .arg("-0")
        .arg(&pid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("kill runs")
        .success();
    assert!(!alive, "the checker child {pid} is still alive");
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_checker_timeout_kills_a_grandchild_that_ignores_sigterm() {
    let scratch = project_scratch("checker-timeout-grandchild");
    let script = write_checker(
        &scratch,
        r#"
script_dir=$(dirname "$0")
echo $$ > "$script_dir/pid"
( trap '' TERM; echo $$ > "$script_dir/grandchild"; while :; do sleep 1; done ) &
wait
"#,
    );
    let main_uri = format!("file://{}", scratch.path("src/main.sl").display());

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"check": {"onSave": "analysis", "path": script, "timeoutSeconds": 1}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": "func main() -> i32 { 0 }\n",
            }
        }),
    );
    client.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": main_uri}}),
    );
    wait_until(|| scratch.path("pid").is_file() && scratch.path("grandchild").is_file());
    let pid = std::fs::read_to_string(scratch.path("pid"))
        .expect("pid file")
        .trim()
        .to_owned();
    let grandchild = std::fs::read_to_string(scratch.path("grandchild"))
        .expect("grandchild pid file")
        .trim()
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let status = client.request(2, "seal/status", json!({}));
        let error = status["result"]["checker"]["lastError"]
            .as_str()
            .unwrap_or_default();
        if error.contains("timed out") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the timeout was not reported: {status}"
        );
        thread::sleep(Duration::from_millis(100));
    }
    for id in [&pid, &grandchild] {
        wait_until(|| {
            !Command::new("kill")
                .arg("-0")
                .arg(id)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("kill runs")
                .success()
        });
    }

    let shutdown = client.request(3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_stalled_client_closes_the_connection_with_a_nonzero_exit() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_seal-lsp"))
        .arg("--stdio")
        .arg("--log-level")
        .arg("off")
        .env("SEAL_LSP_TEST_OUTGOING_MESSAGES", "8")
        .env("SEAL_LSP_TEST_OUTGOING_GRACE_MS", "50")
        .env("SEAL_LSP_TEST_JOIN_TIMEOUT_MS", "100")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the server binary starts");
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let _stdout = child.stdout.take().expect("stdout is piped");
    let initialize = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"processId\":null,\"capabilities\":{},\"workspaceFolders\":null}}";
    let initialized = "{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}";
    let mut wire = String::new();
    for body in [initialize, initialized] {
        wire.push_str(&format!("Content-Length: {}\r\n\r\n{}", body.len(), body));
    }
    for id in 2..402 {
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"seal/status\",\"params\":{{}}}}"
        );
        wire.push_str(&format!("Content-Length: {}\r\n\r\n{}", body.len(), body));
    }
    stdin.write_all(wire.as_bytes()).expect("requests write");
    stdin.flush().expect("requests flush");

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child is waited") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the server hung with a stalled client");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert!(
        !status.success(),
        "a stalled client must produce a nonzero exit: {status:?}"
    );
    drop(stdin);
}

#[test]
fn protocol_errors_and_bad_input_do_not_kill_the_server() {
    let mut client = Client::start();

    let early = client.request(1, "seal/status", json!({}));
    assert_eq!(early["error"]["code"], -32002);

    client.send_raw("{this is not json");

    let initialize = client.initialize(2);
    assert!(initialize["result"]["capabilities"].is_object());

    let duplicate = client.request(3, "initialize", json!({"capabilities": {}}));
    assert_eq!(duplicate["error"]["code"], -32600);

    let unknown = client.request(4, "textDocument/rename", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);

    let invalid_params = client.request(5, "textDocument/documentSymbol", json!({}));
    assert_eq!(invalid_params["error"]["code"], -32602);

    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(1));
}

/// Requests full semantic tokens, retrying the documented cancellation answer.
///
/// The token deadline is 100 ms on the latency lane; a busy test machine can
/// expire it before the task runs. A client retries in that case, so the test
/// does too, and only a non-cancellation error fails.
fn request_tokens(client: &mut Client, uri: &str, mut id: i64) -> (Value, i64) {
    for _ in 0..5 {
        let response = client.request(
            id,
            "textDocument/semanticTokens/full",
            json!({"textDocument": {"uri": uri}}),
        );
        id += 1;
        if response["result"].is_object() {
            return (response, id);
        }
        assert_eq!(response["error"]["code"], -32800, "{response}");
    }
    panic!("semantic tokens kept being cancelled");
}

/// Decodes the protocol's relative token encoding into absolute positions.
fn decode_tokens(data: &[Value]) -> Vec<(u32, u32, u32, u32, u32)> {
    let numbers: Vec<u32> = data
        .iter()
        .map(|field| u32::try_from(field.as_u64().expect("a number")).expect("fits"))
        .collect();
    assert_eq!(numbers.len() % 5, 0, "a token has five fields");
    let mut line = 0u32;
    let mut start = 0u32;
    let mut tokens = Vec::with_capacity(numbers.len() / 5);
    for fields in numbers.chunks_exact(5) {
        line += fields[0];
        start = if fields[0] == 0 {
            start + fields[1]
        } else {
            fields[1]
        };
        tokens.push((line, start, fields[2], fields[3], fields[4]));
    }
    tokens
}

#[test]
fn semantic_tokens_answer_full_requests() {
    let mut client = Client::start();
    let initialize = client.initialize(1);
    let provider = &initialize["result"]["capabilities"]["semanticTokensProvider"];
    assert_eq!(provider["full"]["delta"], json!(true));
    assert!(provider.get("range").is_none() || provider["range"].is_null());
    assert_eq!(
        provider["legend"]["tokenTypes"]
            .as_array()
            .expect("token types")
            .len(),
        18
    );
    assert_eq!(
        provider["legend"]["tokenTypes"]
            .as_array()
            .expect("token types")[17],
        json!("constParameter")
    );
    assert_eq!(
        provider["legend"]["tokenModifiers"]
            .as_array()
            .expect("token modifiers")
            .len(),
        9
    );
    client.notify("initialized", json!({}));

    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "struct Point { x: i32 }\n",
            }
        }),
    );
    let (first, next) = request_tokens(&mut client, URI, 2);
    let data = first["result"]["data"].as_array().expect("token data");
    assert!(!data.is_empty());
    let tokens = decode_tokens(data);
    assert!(
        tokens
            .windows(2)
            .all(|pair| (pair[0].0, pair[0].1) < (pair[1].0, pair[1].1)),
        "{tokens:?}"
    );
    assert!(tokens.contains(&(0, 0, 6, 10, 0)), "{tokens:?}");
    assert!(tokens.contains(&(0, 7, 5, 1, 2)), "{tokens:?}");
    assert!(tokens.contains(&(0, 15, 1, 5, 2)), "{tokens:?}");

    let (again, next) = request_tokens(&mut client, URI, next);
    assert_eq!(first["result"]["data"], again["result"]["data"]);

    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": "file:///ws/empty.sl",
                "languageId": "seal",
                "version": 1,
                "text": "",
            }
        }),
    );
    let empty = client.request(
        next,
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": "file:///ws/empty.sl"}}),
    );
    assert_eq!(empty["result"]["data"], json!([]));

    let unopened = client.request(
        next + 1,
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": "file:///ws/missing.sl"}}),
    );
    assert_eq!(unopened["result"]["data"], json!([]));

    let status = client.request(next + 2, "seal/status", json!({}));
    let status = &status["result"];
    assert!(
        status["semanticTokens"]["requests"]
            .as_u64()
            .expect("count")
            >= 2
    );
    assert!(status["semanticTokens"]["lastMs"].is_number());

    let shutdown = client.request(next + 3, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

/// Sends a request, retrying the documented cancellation answer.
fn request_retry(client: &mut Client, mut id: i64, method: &str, params: Value) -> (Value, i64) {
    for _ in 0..5 {
        let response = client.request(id, method, params.clone());
        id += 1;
        if response.get("error").is_none() {
            return (response, id);
        }
        assert_eq!(response["error"]["code"], -32800, "{response}");
    }
    panic!("{method} kept being cancelled");
}

/// Sends a delta request, retrying the documented cancellation answer.
fn request_token_delta(
    client: &mut Client,
    uri: &str,
    previous_result_id: &str,
    mut id: i64,
) -> (Value, i64) {
    for _ in 0..5 {
        let response = client.request(
            id,
            "textDocument/semanticTokens/full/delta",
            json!({
                "textDocument": {"uri": uri},
                "previousResultId": previous_result_id,
            }),
        );
        id += 1;
        if response["result"].is_object() {
            return (response, id);
        }
        assert_eq!(response["error"]["code"], -32800, "{response}");
    }
    panic!("semantic token deltas kept being cancelled");
}

/// Returns the flat array of a full token response.
fn token_data(response: &Value) -> Vec<u32> {
    response["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("a full token response: {response}"))
        .iter()
        .map(|field| u32::try_from(field.as_u64().expect("a number")).expect("fits"))
        .collect()
}

/// Applies a delta response to the array the client already holds.
fn apply_token_edits(old: &[u32], response: &Value) -> Vec<u32> {
    let edits = response["result"]["edits"]
        .as_array()
        .unwrap_or_else(|| panic!("a delta response: {response}"));
    let mut data = old.to_vec();
    for edit in edits {
        let start = edit["start"].as_u64().expect("an edit start") as usize;
        let delete = edit["deleteCount"].as_u64().expect("an edit delete count") as usize;
        let inserted: Vec<u32> = edit
            .get("data")
            .and_then(Value::as_array)
            .map(|fields| {
                fields
                    .iter()
                    .map(|field| u32::try_from(field.as_u64().expect("a number")).expect("fits"))
                    .collect()
            })
            .unwrap_or_default();
        data.splice(start..start + delete, inserted);
    }
    data
}

#[test]
fn folding_and_selection_ranges_answer_over_stdio() {
    let text = concat!(
        "module main;\n",
        "\n",
        "use app::{\n",
        "    one,\n",
        "    two,\n",
        "};\n",
        "\n",
        "// first\n",
        "// second\n",
        "\n",
        "func outer() {\n",
        "    let total = alpha + 1;\n",
        "    total\n",
        "}\n",
    );
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": text,
            }
        }),
    );

    let (folding, next) = request_retry(
        &mut client,
        2,
        "textDocument/foldingRange",
        json!({"textDocument": {"uri": URI}}),
    );
    let folds = folding["result"].as_array().expect("an array of folds");
    for kind in ["imports", "comment", "region"] {
        assert!(
            folds.iter().any(|fold| fold["kind"] == kind),
            "missing a {kind} fold: {folding}"
        );
    }
    let mut seen = std::collections::HashSet::new();
    for fold in folds {
        assert!(
            fold["startLine"].as_u64() < fold["endLine"].as_u64(),
            "a one-line fold: {fold}"
        );
        assert!(
            seen.insert((fold["startLine"].as_u64(), fold["endLine"].as_u64())),
            "a duplicate line fold: {fold}"
        );
    }

    let (selection, next) = request_retry(
        &mut client,
        next,
        "textDocument/selectionRange",
        json!({
            "textDocument": {"uri": URI},
            "positions": [
                {"line": 11, "character": 16},
                {"line": 12, "character": 0},
            ],
        }),
    );
    let chains = selection["result"]
        .as_array()
        .expect("one chain per position");
    assert_eq!(chains.len(), 2, "{selection}");
    let mut depth = 0;
    let mut current = Some(&chains[0]);
    while let Some(chain) = current {
        depth += 1;
        let range = &chain["range"];
        assert!(range["start"]["line"].as_u64() <= range["end"]["line"].as_u64());
        if let Some(parent) = chain.get("parent") {
            let outer = &parent["range"];
            let inner = range;
            let outer_start = (
                outer["start"]["line"].as_u64(),
                outer["start"]["character"].as_u64(),
            );
            let outer_end = (
                outer["end"]["line"].as_u64(),
                outer["end"]["character"].as_u64(),
            );
            let inner_start = (
                inner["start"]["line"].as_u64(),
                inner["start"]["character"].as_u64(),
            );
            let inner_end = (
                inner["end"]["line"].as_u64(),
                inner["end"]["character"].as_u64(),
            );
            assert!(outer_start <= inner_start, "{selection}");
            assert!(inner_end <= outer_end, "{selection}");
        }
        current = chain.get("parent");
    }
    assert!(depth >= 5, "a short chain: {selection}");

    const BROKEN: &str = "file:///ws/broken.sl";
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": BROKEN,
                "languageId": "seal",
                "version": 1,
                "text": "func broken(\n",
            }
        }),
    );
    let (broken_folding, next) = request_retry(
        &mut client,
        next,
        "textDocument/foldingRange",
        json!({"textDocument": {"uri": BROKEN}}),
    );
    assert!(broken_folding["result"].is_array(), "{broken_folding}");
    let (broken_selection, next) = request_retry(
        &mut client,
        next,
        "textDocument/selectionRange",
        json!({
            "textDocument": {"uri": BROKEN},
            "positions": [{"line": 0, "character": 6}],
        }),
    );
    let broken_chains = broken_selection["result"]
        .as_array()
        .expect("a chain for the broken file");
    assert_eq!(broken_chains.len(), 1);
    assert!(broken_chains[0]["range"]["end"].is_object());

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn semantic_token_deltas_apply_to_the_previous_array() {
    const BEFORE: &str = "func first() {}\nfunc second() {}\n";
    const AFTER: &str = "func first() {}\nfunc second() {}\nfunc third() {}\n";
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": BEFORE,
            }
        }),
    );
    let (full, next) = request_tokens(&mut client, URI, 2);
    let result_id = full["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();
    assert!(!result_id.is_empty());
    let old = token_data(&full);

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": AFTER}],
        }),
    );
    let (delta, next) = request_token_delta(&mut client, URI, &result_id, next);
    let applied = apply_token_edits(&old, &delta);

    let (fresh, next) = request_tokens(&mut client, URI, next);
    assert_eq!(applied, token_data(&fresh));
    assert_ne!(applied, old);
    assert!(
        !delta["result"]["resultId"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );

    let status = client.request(next, "seal/status", json!({}));
    assert!(
        status["result"]["semanticTokens"]["deltas"]
            .as_u64()
            .expect("a delta count")
            >= 1
    );
    let shutdown = client.request(next + 1, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_single_character_edit_is_one_delta_edit() {
    let before: String = (0..250)
        .map(|index| format!("func f{index}() {{}}\n"))
        .collect();
    let after = before.replace("func f125() {}", "func f125x() {}");
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": before,
            }
        }),
    );
    let (full, next) = request_tokens(&mut client, URI, 2);
    let result_id = full["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();
    let old = token_data(&full);
    assert_eq!(old.len(), 500 * 5);

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": after}],
        }),
    );
    let (delta, next) = request_token_delta(&mut client, URI, &result_id, next);
    let edits = delta["result"]["edits"]
        .as_array()
        .expect("a delta response");
    assert_eq!(edits.len(), 1, "{delta}");
    let applied = apply_token_edits(&old, &delta);

    let (fresh, next) = request_tokens(&mut client, URI, next);
    assert_eq!(applied, token_data(&fresh));

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn an_unknown_or_missed_result_id_answers_full_tokens() {
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "func first() {}\n",
            }
        }),
    );
    let (full, next) = request_tokens(&mut client, URI, 2);
    let result_id = full["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();

    let (unknown, next) = request_token_delta(&mut client, URI, "not-a-result-id", next);
    assert!(unknown["result"]["data"].is_array(), "{unknown}");
    assert!(unknown["result"].get("edits").is_none(), "{unknown}");

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": "func first() {}\nfunc second() {}\n"}],
        }),
    );
    let (stale, next) = request_token_delta(&mut client, URI, &result_id, next);
    assert!(stale["result"]["data"].is_array(), "{stale}");
    assert!(stale["result"].get("edits").is_none(), "{stale}");

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn an_edit_during_a_semantic_token_request_never_returns_old_tokens() {
    const BEFORE: &str = "func first() {}\n";
    const AFTER: &str = "func second() {\n  let count = 42;\n}\n";
    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_SEMANTIC_TOKENS_DELAY_MS", "500")]);
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": BEFORE,
            }
        }),
    );
    let (old, next) = request_tokens(&mut client, URI, 2);
    let old_id = old["result"]["resultId"]
        .as_str()
        .expect("an old result id")
        .to_owned();
    let old_data = token_data(&old);

    let request_id = next;
    client.send(json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "textDocument/semanticTokens/full",
        "params": {"textDocument": {"uri": URI}},
    }));
    let status_id = request_id + 1;
    let status = client.request(status_id, "seal/status", json!({}));
    assert!(
        status["result"]["inFlight"].as_u64().expect("inFlight") >= 1,
        "{status}"
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": AFTER}],
        }),
    );
    let response = client.wait_for(|message| message.get("id") == Some(&json!(request_id)));
    assert!(response.get("error").is_none(), "{response}");
    let data = token_data(&response);
    let new_id = response["result"]["resultId"]
        .as_str()
        .expect("a fresh result id");
    assert_ne!(new_id, old_id);
    assert_ne!(data, old_data);
    let tokens = decode_tokens(response["result"]["data"].as_array().expect("token data"));
    assert!(
        tokens
            .iter()
            .any(|token| token.0 == 1 && token.1 == 2 && token.2 == 3),
        "{tokens:?}"
    );
    assert!(
        tokens
            .iter()
            .any(|token| token.0 == 1 && token.1 == 6 && token.2 == 5),
        "{tokens:?}"
    );
    assert!(
        tokens
            .iter()
            .any(|token| token.0 == 1 && token.1 == 14 && token.2 == 2),
        "{tokens:?}"
    );

    let (fresh, next) = request_tokens(&mut client, URI, status_id + 1);
    assert_eq!(token_data(&fresh), data);
    assert_eq!(fresh["result"]["resultId"].as_str(), Some(new_id));

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_desynchronized_document_clears_diagnostics_and_recovers_from_a_full_change() {
    let faulty = "func broken(\n  let s = \"é\";\n}\n";
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": faulty,
            }
        }),
    );
    let published = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == URI
            && message["params"]["version"] == 1
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });
    assert!(
        !published["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .is_empty()
    );

    let line = faulty.lines().nth(1).expect("the second line");
    let column = line.find('é').expect("the multi-byte character") as u32;
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{
                "range": {
                    "start": {"line": 1, "character": column + 1},
                    "end": {"line": 1, "character": column + 2},
                },
                "text": "x",
            }],
        }),
    );
    let warning = client.wait_for(|message| message["method"] == "window/showMessage");
    let message = warning["params"]["message"]
        .as_str()
        .expect("a warning message");
    assert!(message.contains("not a valid edit"), "{message}");
    let cleared = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == URI
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });
    assert!(
        cleared["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .is_empty()
    );

    let status = client.request(2, "seal/status", json!({}));
    let documents = &status["result"]["documents"];
    assert_eq!(documents["desynchronized"], 1, "{status}");
    assert_eq!(documents["overlayBytes"], 0, "{status}");
    assert_eq!(documents["warnings"], 1, "{status}");
    assert_eq!(documents["ignoredUpdates"], 0, "{status}");

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 3},
            "contentChanges": [{
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
                "text": "x",
            }],
        }),
    );
    let status = client.request(3, "seal/status", json!({}));
    let documents = &status["result"]["documents"];
    assert_eq!(documents["desynchronized"], 1, "{status}");
    assert_eq!(documents["warnings"], 1, "{status}");
    assert_eq!(documents["ignoredUpdates"], 1, "{status}");

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 4},
            "contentChanges": [{"text": faulty}],
        }),
    );
    let recovered = client.wait_for(|message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == URI
            && message["params"]["version"] == 4
            && !message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });
    assert!(
        !recovered["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .is_empty()
    );
    let status = client.request(4, "seal/status", json!({}));
    let documents = &status["result"]["documents"];
    assert_eq!(documents["synced"], 1, "{status}");
    assert_eq!(documents["desynchronized"], 0, "{status}");
    assert_eq!(documents["overlayBytes"], faulty.len(), "{status}");

    let (tokens, next) = request_tokens(&mut client, URI, 5);
    assert!(!token_data(&tokens).is_empty());
    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_rejected_oversized_document_is_not_analyzed_and_recovers() {
    let huge = "x".repeat(16 * 1024 * 1024 + 1);
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": huge,
            }
        }),
    );
    let warning = client.wait_for(|message| message["method"] == "window/showMessage");
    let message = warning["params"]["message"]
        .as_str()
        .expect("a warning message");
    assert!(message.contains("maximum size"), "{message}");
    let status = client.request(2, "seal/status", json!({}));
    let documents = &status["result"]["documents"];
    assert_eq!(documents["rejectedTooLarge"], 1, "{status}");
    assert_eq!(documents["overlayBytes"], 0, "{status}");
    assert_eq!(documents["warnings"], 1, "{status}");
    assert_eq!(documents["rejectedTransitions"], 1, "{status}");
    let tokens = client.request(
        3,
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": URI}}),
    );
    assert!(
        tokens["result"]["data"]
            .as_array()
            .expect("token data")
            .is_empty()
    );
    assert!(
        tokens["result"].get("resultId").is_none_or(Value::is_null),
        "{tokens}"
    );

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [{"text": "func recovered() {}\n"}],
        }),
    );
    let status = client.request(4, "seal/status", json!({}));
    let documents = &status["result"]["documents"];
    assert_eq!(documents["synced"], 1, "{status}");
    assert_eq!(documents["rejectedTooLarge"], 0, "{status}");
    assert_eq!(
        documents["overlayBytes"],
        "func recovered() {}\n".len(),
        "{status}"
    );
    let (tokens, next) = request_tokens(&mut client, URI, 5);
    assert!(!token_data(&tokens).is_empty());
    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_multi_edit_batch_produces_tokens_at_the_final_positions() {
    const BEFORE: &str = "func main() {\n  let value = 1;\n}\n";
    const AFTER: &str = "func main() {\n  let n = 42;\n}\n";
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": BEFORE,
            }
        }),
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 2},
            "contentChanges": [
                {
                    "range": {"start": {"line": 1, "character": 6}, "end": {"line": 1, "character": 11}},
                    "text": "n",
                },
                {
                    "range": {"start": {"line": 1, "character": 10}, "end": {"line": 1, "character": 11}},
                    "text": "42",
                },
            ],
        }),
    );
    let (tokens, next) = request_tokens(&mut client, URI, 2);
    let data = token_data(&tokens);
    let decoded = decode_tokens(tokens["result"]["data"].as_array().expect("token data"));
    assert!(
        decoded
            .iter()
            .any(|token| token.0 == 1 && token.1 == 6 && token.2 == 1),
        "{decoded:?}"
    );
    assert!(
        decoded
            .iter()
            .any(|token| token.0 == 1 && token.1 == 10 && token.2 == 2),
        "{decoded:?}"
    );
    assert!(
        !decoded
            .iter()
            .any(|token| token.0 == 1 && token.1 == 6 && token.2 == 5),
        "{decoded:?}"
    );

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": URI, "version": 3},
            "contentChanges": [{"text": AFTER}],
        }),
    );
    let (full, next) = request_tokens(&mut client, URI, next);
    assert_eq!(token_data(&full), data);
    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn a_delta_request_with_a_foreign_or_tampered_result_id_returns_full_tokens() {
    let other = "file:///ws/other.sl";
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "func first() {}\n",
            }
        }),
    );
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": other,
                "languageId": "seal",
                "version": 1,
                "text": "func other() {}\n",
            }
        }),
    );
    let (first, next) = request_tokens(&mut client, URI, 2);
    let first_id = first["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();
    let (second, next) = request_tokens(&mut client, other, next);
    let other_id = second["result"]["resultId"]
        .as_str()
        .expect("another result id")
        .to_owned();
    let tampered = format!("{first_id}x");
    let (wrong, next) = request_token_delta(&mut client, URI, &other_id, next);
    assert!(wrong["result"]["data"].is_array(), "{wrong}");
    assert!(wrong["result"].get("edits").is_none(), "{wrong}");
    let (mismatch, next) = request_token_delta(&mut client, URI, &tampered, next);
    assert!(mismatch["result"]["data"].is_array(), "{mismatch}");
    assert!(mismatch["result"].get("edits").is_none(), "{mismatch}");

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn closing_a_document_drops_its_token_cache() {
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "func first() {}\n",
            }
        }),
    );
    let (full, next) = request_tokens(&mut client, URI, 2);
    let result_id = full["result"]["resultId"]
        .as_str()
        .expect("a result id")
        .to_owned();
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": URI}}),
    );
    let status = client.request(next, "seal/status", json!({}));
    assert_eq!(status["result"]["semanticTokens"]["cachedFiles"], 0);
    assert_eq!(status["result"]["semanticTokens"]["cachedBytes"], 0);
    let next = next + 1;

    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": URI,
                "languageId": "seal",
                "version": 1,
                "text": "func first() {}\n",
            }
        }),
    );
    let (reopened, next) = request_token_delta(&mut client, URI, &result_id, next);
    assert!(reopened["result"]["data"].is_array(), "{reopened}");
    assert!(reopened["result"].get("edits").is_none(), "{reopened}");

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn opening_and_closing_many_files_keeps_the_cache_bounded() {
    let mut client = Client::start();
    client.initialize(1);
    client.notify("initialized", json!({}));
    let mut next = 2;
    for index in 0..50 {
        let uri = format!("file:///ws/cache-{index}.sl");
        client.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "seal",
                    "version": 1,
                    "text": "func cached() {}\n",
                }
            }),
        );
        let (_, after) = request_tokens(&mut client, &uri, next);
        next = after;
        client.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        );
    }
    let status = client.request(next, "seal/status", json!({}));
    let tokens = &status["result"]["semanticTokens"];
    assert_eq!(tokens["cachedFiles"], 0);
    assert_eq!(tokens["cachedBytes"], 0);

    let shutdown = client.request(next + 1, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn pull_diagnostics_open_does_not_run_the_workspace_header_pass() {
    let scratch = Scratch::new("pull-open-no-header-pass");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
         version = \"0.1.0\"\nedition = \"2026\"\n",
    );
    let lib_text = "public func answer() -> i32 { 42 }\n";
    scratch.file("src/lib.sl", lib_text);
    scratch.file(
        "tests/check.sl",
        "@test\nfunc check() {\n  let value: i32 = \"text\";\n}\n",
    );
    let lib_uri = file_uri(&scratch, "src/lib.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"diagnostic": {"dynamicRegistration": false}}
        }),
        json!({"diagnostics": {"initialSweep": false}}),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": lib_uri,
                "languageId": "seal",
                "version": 1,
                "text": lib_text,
            }
        }),
    );
    thread::sleep(Duration::from_millis(500));

    let status = client.request(2, "seal/status", json!({}));
    assert_eq!(status["result"]["pullDiagnostics"], true, "{status}");
    assert_eq!(
        status["result"]["background"]["headerPassRunning"], false,
        "{status}"
    );
    assert_eq!(status["result"]["views"]["installed"], 2, "{status}");
    assert_eq!(status["result"]["views"]["loaded"], 1, "{status}");
    assert_eq!(status["result"]["views"]["released"], 0, "{status}");
    finish(&mut client, 3);
}

#[test]
fn shared_open_document_does_not_pin_target_views_after_the_header_pass() {
    let scratch = Scratch::new("shared-open-target-view");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
         version = \"0.1.0\"\nedition = \"2026\"\n",
    );
    let lib_text = "public func answer() -> i32 { 42 }\n";
    scratch.file("src/lib.sl", lib_text);
    scratch.file("tests/check.sl", "@test\nfunc check() {}\n");
    let lib_uri = file_uri(&scratch, "src/lib.sl");

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"diagnostics": {"initialSweep": false}}),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": lib_uri,
                "languageId": "seal",
                "version": 1,
                "text": lib_text,
            }
        }),
    );
    thread::sleep(Duration::from_millis(400));
    wait_for_sweep(&mut client);

    let status = client.request(2, "seal/status", json!({}));
    assert_eq!(status["result"]["views"]["installed"], 2, "{status}");
    assert_eq!(status["result"]["views"]["loaded"], 1, "{status}");
    assert!(
        status["result"]["views"]["released"]
            .as_u64()
            .is_some_and(|released| released >= 1),
        "{status}"
    );
    finish(&mut client, 3);
}

#[test]
fn loaded_target_views_stay_within_the_retention_budget() {
    let scratch = Scratch::new("target-view-budget");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
         version = \"0.1.0\"\nedition = \"2026\"\n",
    );
    let lib_text = "public func answer() -> i32 { 42 }\n";
    scratch.file("src/lib.sl", lib_text);
    let tests = [
        ("tests/first.sl", "@test\nfunc first() {}\n"),
        ("tests/second.sl", "@test\nfunc second() {}\n"),
        ("tests/third.sl", "@test\nfunc third() {}\n"),
    ];
    for (path, text) in tests {
        scratch.file(path, text);
    }

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"diagnostic": {"dynamicRegistration": false}}
        }),
        json!({"diagnostics": {"initialSweep": false}}),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    for (path, text) in tests {
        let uri = file_uri(&scratch, path);
        client.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "seal",
                    "version": 1,
                    "text": text,
                }
            }),
        );
    }

    let mut id = 2;
    for (path, _) in tests {
        let uri = file_uri(&scratch, path);
        let report = client.request(
            id,
            "textDocument/diagnostic",
            json!({"textDocument": {"uri": uri}}),
        );
        id += 1;
        assert_eq!(report["result"]["kind"], "full", "{report}");
        assert_eq!(report["result"]["items"], json!([]), "{report}");
    }

    let status = client.request(id, "seal/status", json!({}));
    id += 1;
    assert_eq!(status["result"]["views"]["installed"], 4, "{status}");
    assert_eq!(status["result"]["views"]["loaded"], 2, "{status}");
    assert!(
        status["result"]["views"]["released"]
            .as_u64()
            .is_some_and(|released| released >= 1),
        "{status}"
    );

    let evicted = file_uri(&scratch, tests[0].0);
    let report = client.request(
        id,
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": evicted}}),
    );
    id += 1;
    assert_eq!(report["result"]["kind"], "full", "{report}");
    assert_eq!(report["result"]["items"], json!([]), "{report}");
    let status = client.request(id, "seal/status", json!({}));
    assert_eq!(status["result"]["views"]["loaded"], 2, "{status}");
    finish(&mut client, id + 1);
}

#[test]
fn semantic_tokens_resolve_imported_names() {
    let scratch = Scratch::new("tokens");
    scratch.file("app.sl", "module app;\npublic struct Point { x: i32 }\n");
    scratch.file(
        "main.sl",
        "module app::main;\nuse app::Point;\nfunc main(value: Point) {}\n",
    );
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));

    let (response, next) = request_tokens(&mut client, &main_uri, 2);
    let data = response["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("token data: {response}"));
    let tokens = decode_tokens(data);
    assert!(tokens.contains(&(1, 4, 3, 0, 0)), "{tokens:?}");
    assert!(tokens.contains(&(1, 9, 5, 1, 0)), "{tokens:?}");
    assert!(tokens.contains(&(2, 17, 5, 1, 0)), "{tokens:?}");

    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

fn file_uri(scratch: &Scratch, relative: &str) -> String {
    format!("file://{}", scratch.path(relative).display())
}

fn watched(uri: &str, typ: u32) -> Value {
    json!({"changes": [{"uri": uri, "type": typ}]})
}

fn published_for(message: &Value, uri: &str, non_empty: bool) -> bool {
    message.get("method") == Some(&json!("textDocument/publishDiagnostics"))
        && message["params"]["uri"] == json!(uri)
        && (message["params"]["diagnostics"]
            .as_array()
            .is_some_and(|diagnostics| !diagnostics.is_empty())
            == non_empty)
}

fn finish(client: &mut Client, id: i64) {
    let shutdown = client.request(id, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn watched_creations_reload_the_project_once_per_notification() {
    let scratch = Scratch::new("watch-create");
    scratch.file("main.sl", "func main() {}\n");
    let extra = file_uri(&scratch, "extra.sl");
    let nested = file_uri(&scratch, "lib/nested.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let before = client.request(2, "seal/status", json!(null));
    let before = before["result"]["projectFiles"].as_u64().expect("a count");

    scratch.file("extra.sl", "func extra( {\n");
    scratch.file("lib/nested.sl", "func nested( {\n");
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({
            "changes": [
                {"uri": extra, "type": 1},
                {"uri": nested, "type": 1},
            ]
        }),
    );
    wait_for_sweep(&mut client);
    let status = client.request(3, "seal/status", json!(null));
    assert_eq!(
        status["result"]["projectFiles"].as_u64(),
        Some(before + 2),
        "{status}"
    );
    client.wait_for(|message| published_for(message, &extra, true));
    client.wait_for(|message| published_for(message, &nested, true));
    finish(&mut client, 4);
}

#[test]
fn watched_changes_refresh_the_diagnostics_of_a_closed_model_file() {
    let scratch = Scratch::new("watch-change");
    scratch.file("main.sl", "func main() -> i32 { 0 }\n");
    let main = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));

    scratch.file("main.sl", "func main( {\n");
    client.notify("workspace/didChangeWatchedFiles", watched(&main, 2));
    client.wait_for(|message| published_for(message, &main, true));
    finish(&mut client, 2);
}

#[test]
fn watched_changes_never_replace_an_open_overlay() {
    let scratch = Scratch::new("watch-overlay");
    scratch.file("main.sl", "func disk() {}\n");
    let main = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main,
                "languageId": "seal",
                "version": 1,
                "text": "func overlay() {}\n",
            }
        }),
    );

    scratch.file("main.sl", "func disk( {\n");
    client.notify("workspace/didChangeWatchedFiles", watched(&main, 2));
    let symbols = client.request(
        2,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": main}}),
    );
    let names: Vec<&str> = symbols["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .filter_map(|symbol| symbol["name"].as_str())
        .collect();
    assert_eq!(names, vec!["overlay"], "{symbols}");
    finish(&mut client, 3);
}

#[test]
fn watched_deletions_remove_a_closed_file_from_the_model() {
    let scratch = Scratch::new("watch-delete");
    scratch.file("main.sl", "func main() {}\n");
    scratch.file("extra.sl", "func extra( {\n");
    let extra = file_uri(&scratch, "extra.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.wait_for(|message| published_for(message, &extra, true));
    let before = client.request(2, "seal/status", json!(null));
    let before = before["result"]["projectFiles"].as_u64().expect("a count");

    std::fs::remove_file(scratch.path("extra.sl")).expect("the file is removed");
    client.notify("workspace/didChangeWatchedFiles", watched(&extra, 3));
    wait_for_sweep(&mut client);
    client.wait_for(|message| published_for(message, &extra, false));
    let status = client.request(4, "seal/status", json!(null));
    assert_eq!(
        status["result"]["projectFiles"].as_u64(),
        Some(before - 1),
        "{status}"
    );
    finish(&mut client, 5);
}

#[test]
fn a_deleted_open_file_keeps_its_overlay_and_diagnostics() {
    let scratch = Scratch::new("watch-delete-open");
    scratch.file("main.sl", "func main() {}\n");
    scratch.file("extra.sl", "func extra() {}\n");
    let extra = file_uri(&scratch, "extra.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let before = client.request(2, "seal/status", json!(null));
    let before = before["result"]["projectFiles"].as_u64().expect("a count");
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": extra,
                "languageId": "seal",
                "version": 1,
                "text": "func open_extra( {\n",
            }
        }),
    );
    client.wait_for(|message| published_for(message, &extra, true));

    std::fs::remove_file(scratch.path("extra.sl")).expect("the file is removed");
    client.notify("workspace/didChangeWatchedFiles", watched(&extra, 3));
    wait_for_sweep(&mut client);
    client.wait_for(|message| published_for(message, &extra, false));
    client.wait_for(|message| published_for(message, &extra, true));
    let status = client.request(3, "seal/status", json!(null));
    assert_eq!(
        status["result"]["projectFiles"].as_u64(),
        Some(before - 1),
        "{status}"
    );
    let symbols = client.request(
        4,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": extra}}),
    );
    let names: Vec<&str> = symbols["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .filter_map(|symbol| symbol["name"].as_str())
        .collect();
    assert_eq!(names, vec!["open_extra"], "{symbols}");
    finish(&mut client, 5);
}

#[test]
fn watched_manifest_changes_reload_the_project() {
    let scratch = Scratch::new("watch-manifest");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main() -> i32 { 0 }\n");
    let manifest = file_uri(&scratch, "seal.toml");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let before = client.request(2, "seal/status", json!(null));
    assert_eq!(before["result"]["primaryPackage"], json!("demo"));

    scratch.file("seal.toml", "this is not toml");
    client.notify("workspace/didChangeWatchedFiles", watched(&manifest, 2));
    wait_for_sweep(&mut client);
    let after = client.request(3, "seal/status", json!(null));
    assert_ne!(after["result"]["primaryPackage"], json!("demo"));
    assert_eq!(after["result"]["primaryFiles"], json!(1), "{after}");
    finish(&mut client, 4);
}

#[test]
fn watched_files_outside_every_root_are_ignored() {
    let scratch = Scratch::new("watch-outside");
    scratch.file("main.sl", "func main() {}\n");
    let outside = Scratch::new("watch-outside-file");
    outside.file("outside.sl", "func outside( {\n");
    let outside_uri = file_uri(&outside, "outside.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    let before = client.request(2, "seal/status", json!(null));
    let before = before["result"]["projectFiles"].as_u64().expect("a count");

    client.notify("workspace/didChangeWatchedFiles", watched(&outside_uri, 1));
    let status = client.request(3, "seal/status", json!(null));
    assert_eq!(status["result"]["projectFiles"].as_u64(), Some(before));
    client.assert_no_match(Duration::from_millis(300), |message| {
        published_for(message, &outside_uri, true)
    });
    finish(&mut client, 4);
}

#[test]
fn watched_reloads_refresh_pull_diagnostics() {
    let scratch = Scratch::new("watch-pull");
    scratch.file("main.sl", "func main() {}\n");
    let extra = file_uri(&scratch, "extra.sl");

    let mut client = Client::start();
    client.request(
        1,
        "initialize",
        json!({
            "processId": null,
            "capabilities": {
                "general": {"positionEncodings": ["utf-8"]},
                "textDocument": {"diagnostic": {"dynamicRegistration": false}},
                "workspace": {"diagnostics": {"refreshSupport": true}},
            },
            "workspaceFolders": [{"uri": scratch.uri(), "name": "workspace"}],
        }),
    );
    client.notify("initialized", json!({}));

    scratch.file("extra.sl", "func extra() {}\n");
    client.notify("workspace/didChangeWatchedFiles", watched(&extra, 1));
    let refresh = client
        .wait_for(|message| message.get("method") == Some(&json!("workspace/diagnostic/refresh")));
    assert!(refresh["id"].is_string(), "{refresh}");
    finish(&mut client, 2);
}

#[test]
fn the_reload_request_reports_the_new_counts() {
    let scratch = Scratch::new("reload-request");
    scratch.file("main.sl", "func main() {}\n");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let before = client.request(2, "seal/status", json!(null));
    let before = before["result"]["projectFiles"].as_u64().expect("a count");

    scratch.file("extra.sl", "func extra() {}\n");
    let reload = client.request(3, "seal/reloadProject", json!(null));
    assert_eq!(reload["result"]["files"], json!(before + 1), "{reload}");
    assert!(reload["result"]["packages"].as_u64().is_some(), "{reload}");
    let status = client.request(4, "seal/status", json!(null));
    assert_eq!(status["result"]["projectFiles"], reload["result"]["files"]);
    finish(&mut client, 5);
}

#[test]
fn the_status_reports_the_syntax_family_and_watched_counters() {
    let scratch = Scratch::new("status-counters");
    scratch.file("main.sl", "func main() {\n  let value = 1;\n}\n");
    let main = file_uri(&scratch, "main.sl");
    let extra = file_uri(&scratch, "extra.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main,
                "languageId": "seal",
                "version": 1,
                "text": "func main() {\n  let value = 1;\n}\n",
            }
        }),
    );
    let folding = client.request(
        2,
        "textDocument/foldingRange",
        json!({"textDocument": {"uri": main}}),
    );
    assert!(!folding["result"].as_array().expect("ranges").is_empty());
    let selection = client.request(
        3,
        "textDocument/selectionRange",
        json!({
            "textDocument": {"uri": main},
            "positions": [{"line": 1, "character": 6}],
        }),
    );
    assert!(!selection["result"].as_array().expect("chains").is_empty());

    scratch.file("extra.sl", "func extra() {}\n");
    client.notify("workspace/didChangeWatchedFiles", watched(&extra, 1));
    let status = client.request(4, "seal/status", json!(null));
    let status = &status["result"];
    assert_eq!(status["folding"]["requests"], 1, "{status}");
    assert!(status["folding"]["lastMs"].is_u64(), "{status}");
    assert_eq!(status["selection"]["requests"], 1, "{status}");
    assert!(status["selection"]["lastMs"].is_u64(), "{status}");
    assert_eq!(status["watchedFiles"]["batches"], 1, "{status}");
    assert_eq!(status["watchedFiles"]["changes"], 1, "{status}");
    assert_eq!(status["watchedFiles"]["reloads"], 1, "{status}");
    finish(&mut client, 5);
}

fn inlay_source() -> &'static str {
    r#"func add(left: i32, right: i32) -> i32 { left + right }
func identity<T>(value: T) -> T { value }
func apply<F: Fn(i32) -> i32>(f: F) -> i32 { f(1) }
struct Pair<T, U> { first: T, second: U }
impl<T> Pair<T, T> {
  func mixed<U>(self: *Pair<T, T>, second: U) -> Pair<T, U> {
    Pair { first: (*self).first, second: second }
  }
}
func main() -> i32 {
  let base = 1;
  let total = add(base, 2);
  let inferred = identity(base);
  let explicit: i32 = identity::<i32>(3);
  let pair = Pair { first: base, second: base };
  let combined = pair.mixed(4);
  let related = apply(|value| value + base);
  total + inferred + explicit + combined.second + related
}
"#
}

fn full_range(source: &str) -> Value {
    let line = source.matches('\n').count();
    json!({
        "start": {"line": 0, "character": 0},
        "end": {"line": line, "character": 0},
    })
}

fn status_is_idle(result: &Value) -> bool {
    let background = &result["background"];
    let gauges = &result["metrics"]["gauges"];
    result["loader"]["loading"] == json!(false)
        && result["loader"]["queuedReads"] == json!(0)
        && result["sweepRemaining"] == json!(0)
        && result["pendingDiagnostics"] == json!(0)
        && background["headerPassRunning"] == json!(false)
        && background["runningDiagnostics"] == json!(0)
        && background["inFlight"] == json!(0)
        && gauges["activeTasks"] == json!(0)
        && gauges["queueLatency"] == json!(0)
        && gauges["queueNormal"] == json!(0)
        && gauges["queueBackground"] == json!(0)
}

fn wait_for_sweep(client: &mut Client) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut id = 100_000;
    loop {
        let status = client.request(id, "seal/status", json!({}));
        id += 1;
        let result = &status["result"];
        if status_is_idle(result) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the initial sweep did not finish: {status}"
        );
    }
}

fn request_hints(client: &mut Client, id: i64, uri: &str, range: Value) -> Vec<Value> {
    let response = client.request(
        id,
        "textDocument/inlayHint",
        json!({"textDocument": {"uri": uri}, "range": range}),
    );
    response["result"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("inlay hints answer an array: {response}"))
}

fn hint_labels(hints: &[Value]) -> Vec<&str> {
    hints
        .iter()
        .filter_map(|hint| hint["label"].as_str())
        .collect()
}

#[test]
fn inlay_hints_are_not_advertised_without_client_support() {
    let scratch = Scratch::new("inlay-unsupported");
    scratch.file("main.sl", "func main() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    let initialize = client.initialize_at(1, &scratch.uri());
    assert!(
        initialize["result"]["capabilities"]
            .get("inlayHintProvider")
            .is_none(),
        "{initialize}"
    );
    client.notify("initialized", json!({}));
    let hints = request_hints(&mut client, 2, &main_uri, full_range("func main() {}\n"));
    assert!(hints.is_empty(), "{hints:?}");
    finish(&mut client, 3);
}

#[test]
fn inlay_hints_cover_categories_and_capability_negotiation() {
    let scratch = Scratch::new("inlay-categories");
    let source = inlay_source();
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    let initialize = client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
            "workspace": {"inlayHint": {"refreshSupport": true}},
        }),
        json!(null),
    );
    let provider = &initialize["result"]["capabilities"]["inlayHintProvider"];
    assert!(provider.is_object(), "{initialize}");
    assert_eq!(provider["resolveProvider"], false, "{initialize}");
    client.notify("initialized", json!({}));

    let hints = request_hints(&mut client, 2, &main_uri, full_range(source));
    let labels = hint_labels(&hints);
    assert!(labels.contains(&": i32"), "{hints:?}");
    assert!(labels.contains(&"left:"), "{hints:?}");
    assert!(labels.contains(&"::<i32>"), "{hints:?}");
    assert!(labels.contains(&"-> i32"), "{hints:?}");
    assert!(
        labels.iter().all(|label| {
            !label.contains(['\n', '\r', '\t'])
                && !label.starts_with('/')
                && !label.contains("SealError")
        }),
        "{hints:?}"
    );
    let parameter = hints
        .iter()
        .find(|hint| hint["label"] == "left:")
        .expect("the left parameter hint");
    assert_eq!(parameter["kind"], 2, "{parameter}");
    assert_eq!(parameter["paddingRight"], true, "{parameter}");
    let type_hint = hints
        .iter()
        .find(|hint| hint["label"] == ": i32")
        .expect("a type hint");
    assert_eq!(type_hint["kind"], 1, "{type_hint}");

    let status = client.request(3, "seal/status", json!({}));
    let status = &status["result"]["inlayHints"];
    assert_eq!(status["supported"], true, "{status}");
    assert_eq!(status["refreshSupport"], true, "{status}");
    assert!(status["requests"].as_u64().is_some_and(|count| count >= 1));
    assert_eq!(status["hints"], hints.len(), "{status}");
    assert!(status["lastMs"].is_u64(), "{status}");
    finish(&mut client, 4);
}

#[test]
fn inlay_hint_categories_can_be_disabled_independently() {
    let scratch = Scratch::new("inlay-config");
    let source = inlay_source();
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {"typeHints": false}}}}),
    );
    let hints = request_hints(&mut client, 2, &main_uri, full_range(source));
    let labels = hint_labels(&hints);
    assert!(
        !labels.iter().any(|label| label.starts_with(": ")),
        "{hints:?}"
    );
    assert!(labels.contains(&"left:"), "{hints:?}");

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {
            "typeHints": true, "parameterHints": false
        }}}}),
    );
    let hints = request_hints(&mut client, 3, &main_uri, full_range(source));
    let labels = hint_labels(&hints);
    assert!(labels.contains(&": i32"), "{hints:?}");
    assert!(
        !labels.iter().any(|label| label.ends_with(':')),
        "{hints:?}"
    );

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {
            "parameterHints": true, "genericHints": false
        }}}}),
    );
    let hints = request_hints(&mut client, 4, &main_uri, full_range(source));
    let labels = hint_labels(&hints);
    assert!(labels.contains(&"left:"), "{hints:?}");
    assert!(
        !labels.iter().any(|label| label.starts_with("::<")),
        "{hints:?}"
    );

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {
            "genericHints": true, "returnTypeHints": false
        }}}}),
    );
    let hints = request_hints(&mut client, 5, &main_uri, full_range(source));
    let labels = hint_labels(&hints);
    assert!(labels.contains(&"::<i32>"), "{hints:?}");
    assert!(
        !labels.iter().any(|label| label.starts_with("-> ")),
        "{hints:?}"
    );

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {
            "returnTypeHints": true, "enable": false
        }}}}),
    );
    let hints = request_hints(&mut client, 6, &main_uri, full_range(source));
    assert!(
        hints.is_empty(),
        "the master switch removes every hint: {hints:?}"
    );
    let status = client.request(7, "seal/status", json!({}));
    assert_eq!(status["result"]["inlayHints"]["enabled"], false);
    finish(&mut client, 8);
}

#[test]
fn inlay_hint_requests_handle_unknown_empty_and_unsupported_documents() {
    let scratch = Scratch::new("inlay-empty");
    scratch.file("main.sl", "func main() {}\n");
    scratch.file("empty.sl", "");
    let main_uri = file_uri(&scratch, "main.sl");
    let empty_uri = file_uri(&scratch, "empty.sl");
    let missing_uri = file_uri(&scratch, "missing.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"textDocument": {"inlayHint": {}}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let missing = request_hints(&mut client, 2, &missing_uri, full_range(""));
    assert!(
        missing.is_empty(),
        "an unknown file has no hints: {missing:?}"
    );
    let empty = request_hints(&mut client, 3, &empty_uri, full_range(""));
    assert!(empty.is_empty(), "an empty file has no hints: {empty:?}");
    let unsupported = client.request(
        4,
        "textDocument/inlayHint",
        json!({
            "textDocument": {"uri": "untitled:main.sl"},
            "range": full_range(""),
        }),
    );
    assert!(unsupported.get("error").is_some(), "{unsupported}");
    let real = request_hints(&mut client, 5, &main_uri, full_range("func main() {}\n"));
    assert!(
        real.is_empty(),
        "a valid document with no subjects is empty: {real:?}"
    );
    finish(&mut client, 6);
}

#[test]
fn inlay_hint_positions_use_the_negotiated_encoding_and_crlf() {
    let scratch = Scratch::new("inlay-encoding");
    let source = "func consume(label: *str, value: i32) {}\r\n\
                  func main() { consume(\"a🦀é\", 2); }\r\n";
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");
    let line = "func main() { consume(\"a🦀é\", 2); }";
    let start = line.find("2);").expect("the second argument") as u32;
    let expected_utf8 = start as u64;
    let expected_utf16 = line[..start as usize].encode_utf16().count() as u64;
    assert_ne!(
        expected_utf8, expected_utf16,
        "the fixture contains an astral char"
    );

    let position_for = |encoding: &str, id: i64| -> (u64, u64) {
        let mut client = Client::start();
        client.initialize_with_capabilities(
            id,
            &scratch.uri(),
            json!({
                "general": {"positionEncodings": [encoding]},
                "textDocument": {"inlayHint": {}},
            }),
            json!(null),
        );
        client.notify("initialized", json!({}));
        wait_for_sweep(&mut client);
        let hints = request_hints(&mut client, id + 1, &main_uri, full_range(source));
        let hint = hints
            .iter()
            .find(|hint| hint["label"] == "value:")
            .expect("the second parameter hint");
        let line = hint["position"]["line"].as_u64().expect("a line");
        let character = hint["position"]["character"].as_u64().expect("a character");
        finish(&mut client, id + 2);
        (line, character)
    };

    assert_eq!(position_for("utf-8", 1), (1, expected_utf8));
    assert_eq!(position_for("utf-16", 10), (1, expected_utf16));
}

fn performance_stats(label: &str, samples: &mut [Duration], budget: Option<Duration>) {
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p95 = samples[samples.len() * 95 / 100];
    let p99 = samples[samples.len() * 99 / 100];
    eprintln!("{label}: p50 {p50:?}, p95 {p95:?}, p99 {p99:?}");
    if let Some(budget) = budget {
        assert!(p95 <= budget, "{label} p95 {p95:?} exceeds {budget:?}");
    }
}

#[test]
fn inlay_hints_are_cached_per_revision_and_stable_across_ranges() {
    let scratch = Scratch::new("inlay-cache");
    let source = inlay_source();
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let first = request_hints(&mut client, 2, &main_uri, full_range(source));
    assert!(!first.is_empty(), "{first:?}");
    let second = request_hints(&mut client, 3, &main_uri, full_range(source));
    assert_eq!(first, second, "the same revision returns identical data");

    let status = client.request(4, "seal/status", json!({}));
    let status = &status["result"]["inlayHints"];
    assert!(
        status["cacheHits"].as_u64().is_some_and(|hits| hits >= 1),
        "{status}"
    );
    assert_eq!(status["cachedFiles"], 1, "{status}");
    assert!(
        status["cachedBytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "{status}"
    );

    // VS Code requests several overlapping viewport ranges for one revision.
    // Each answer must be the exact projection of the cached whole-file list.
    let narrow = json!({
        "start": {"line": 9, "character": 0},
        "end": {"line": 11, "character": 0},
    });
    let narrow_hints = request_hints(&mut client, 5, &main_uri, narrow);
    let expected: Vec<Value> = first
        .iter()
        .filter(|hint| matches!(hint["position"]["line"].as_u64(), Some(9 | 10)))
        .cloned()
        .collect();
    assert_eq!(narrow_hints, expected, "a viewport range is a projection");
    finish(&mut client, 6);
}

#[test]
fn an_incomplete_package_answers_content_modified_and_refreshes() {
    let scratch = Scratch::new("inlay-incomplete");
    let source = inlay_source();
    scratch.file("main.sl", source);
    scratch.file("extra.sl", "func extra() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");
    let extra_uri = file_uri(&scratch, "extra.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
            "workspace": {"inlayHint": {"refreshSupport": true}},
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    // The initial-load refresh is a separate event from the failure refresh.
    let initial_refresh = client
        .wait_for(|message| message.get("method") == Some(&json!("workspace/inlayHint/refresh")));
    client.send(json!({"jsonrpc": "2.0", "id": initial_refresh["id"], "result": null}));

    // Remove a model file from disk without a model reload: the file is still
    // planned, so the package cannot prove any inferred fact right now.
    std::fs::remove_file(scratch.path("extra.sl")).expect("the file is removed");
    client.notify("workspace/didChangeWatchedFiles", watched(&extra_uri, 2));
    let refused = client.request(
        2,
        "textDocument/inlayHint",
        json!({"textDocument": {"uri": main_uri}, "range": full_range(source)}),
    );
    assert_eq!(refused["error"]["code"], -32801, "{refused}");

    let status = client.request(3, "seal/status", json!({}));
    let status = &status["result"]["inlayHints"];
    assert!(
        status["notReady"].as_u64().is_some_and(|count| count >= 1),
        "{status}"
    );
    let refresh = client
        .wait_for(|message| message.get("method") == Some(&json!("workspace/inlayHint/refresh")));
    client.send(json!({"jsonrpc": "2.0", "id": refresh["id"], "result": null}));

    finish(&mut client, 4);
}

#[test]
fn inlay_hints_refresh_only_for_capable_clients() {
    let scratch = Scratch::new("inlay-refresh");
    scratch.file("main.sl", "func main() {}\n");

    let mut plain = Client::start();
    plain.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
        }),
        json!(null),
    );
    plain.notify("initialized", json!({}));
    plain.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {"typeHints": false}}}}),
    );
    plain.assert_no_match(Duration::from_millis(250), |message| {
        message.get("method") == Some(&json!("workspace/inlayHint/refresh"))
    });
    finish(&mut plain, 2);

    let mut capable = Client::start();
    capable.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
            "workspace": {"inlayHint": {"refreshSupport": true}},
        }),
        json!(null),
    );
    capable.notify("initialized", json!({}));
    let first = capable
        .wait_for(|message| message.get("method") == Some(&json!("workspace/inlayHint/refresh")));
    capable.send(json!({"jsonrpc": "2.0", "id": first["id"], "result": null}));
    capable.notify(
        "workspace/didChangeConfiguration",
        json!({"settings": {"seal": {"inlayHints": {"typeHints": false}}}}),
    );
    let refresh = capable
        .wait_for(|message| message.get("method") == Some(&json!("workspace/inlayHint/refresh")));
    capable.send(json!({"jsonrpc": "2.0", "id": refresh["id"], "result": null}));
    let status = capable.request(2, "seal/status", json!({}));
    let status = &status["result"]["inlayHints"];
    assert!(
        status["refreshRequests"]
            .as_u64()
            .is_some_and(|count| count >= 2),
        "{status}"
    );
    finish(&mut capable, 3);
}

fn send_storm_edit(client: &mut Client, uri: &str, edit: i32) -> String {
    let latest = storm_source(if (edit + 1) % 2 == 0 { "\"text\"" } else { "1" });
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": edit + 2},
            "contentChanges": [{"text": latest}],
        }),
    );
    latest
}

fn storm_source(value: &str) -> String {
    // Enough surrounding code that a revision is still being analyzed when the
    // next edit arrives; a three-line file can finish before the storm starts.
    let mut source = String::new();
    for index in 0..60 {
        source.push_str(&format!(
            "func filler{index}(x: i32) -> i32 {{ x + {index} }}\n"
        ));
    }
    source.push_str(&format!("func main() {{\n  let value = {value};\n}}\n"));
    source
}

#[test]
fn inlay_hints_never_answer_a_typing_storm_with_stale_empty_data() {
    let _heavy = HEAVY_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new("inlay-storm");
    let initial = storm_source("1");
    scratch.file("main.sl", &initial);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"inlayHint": {}},
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": initial,
            }
        }),
    );
    wait_for_sweep(&mut client);
    let warm = request_hints(&mut client, 2, &main_uri, full_range(&initial));
    assert!(hint_labels(&warm).contains(&": i32"), "{warm:?}");

    let mut latest = initial.clone();
    for edit in 0..50 {
        latest = send_storm_edit(&mut client, &main_uri, edit);
    }

    // The request starts on the revision the first half installed; the second
    // half keeps moving the host while the task runs.
    for id in [900, 901] {
        client.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/inlayHint",
            "params": {"textDocument": {"uri": main_uri}, "range": full_range(&initial)},
        }));
    }
    client.notify("$/cancelRequest", json!({"id": 901}));
    for edit in 50..100 {
        latest = send_storm_edit(&mut client, &main_uri, edit);
    }

    let storm = client.wait_for(|message| message.get("id") == Some(&json!(900)));
    if let Some(error) = storm.get("error") {
        assert!(
            matches!(error["code"].as_i64(), Some(-32800) | Some(-32801)),
            "{storm}"
        );
    } else {
        let hints = storm["result"].as_array().expect("an array or an error");
        assert!(!hints.is_empty(), "a transient empty answer: {storm}");
    }
    let cancelled = client.wait_for(|message| message.get("id") == Some(&json!(901)));
    assert!(
        !cancelled["result"]
            .as_array()
            .is_some_and(|hints| hints.is_empty()),
        "a cancelled request never answers an empty list: {cancelled}"
    );

    let barrier = client.request(902, "seal/status", json!({}));
    assert!(barrier["result"].is_object(), "{barrier}");
    assert!(
        barrier["result"]["inlayHints"]["staleRetries"]
            .as_u64()
            .is_some_and(|count| count >= 1),
        "the storm forced a stale retry: {barrier}"
    );
    wait_for_sweep(&mut client);
    let settled = request_hints(&mut client, 903, &main_uri, full_range(&latest));
    assert!(
        hint_labels(&settled).contains(&": *str"),
        "the settled revision answers its own type: {settled:?}"
    );
    finish(&mut client, 904);
}

#[test]
#[ignore = "performance evidence, run in release"]
fn watched_batches_of_one_hundred_files_are_measured() {
    let scratch = Scratch::new("perf-watch");
    scratch.file("main.sl", "func main() {}\n");
    for index in 0..100 {
        scratch.file(&format!("gen/f{index}.sl"), "func generated() {}\n");
    }
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));

    let changes: Vec<Value> = (0..100)
        .map(|index| {
            json!({
                "uri": file_uri(&scratch, &format!("gen/f{index}.sl")),
                "type": 1,
            })
        })
        .collect();
    let mut samples = Vec::with_capacity(100);
    let mut next = 2;
    for _ in 0..100 {
        client.notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": changes}),
        );
        let started = Instant::now();
        let status = client.request(next, "seal/status", json!(null));
        samples.push(started.elapsed());
        assert!(
            status["result"]["projectFiles"]
                .as_u64()
                .is_some_and(|files| files >= 101),
            "{status}"
        );
        next += 1;
    }
    performance_stats("watched batch, 100 files", &mut samples, None);
    finish(&mut client, next);
}

/// A loose folder is one package per directory: names declared in another
/// folder must not complete or resolve in the open file.
#[test]
fn another_folder_does_not_leak_into_completion_or_hover() {
    let scratch = Scratch::new("isolation");
    scratch.file("main.sl", "func main() {\n    \n}\n");
    scratch.file(
        "scratch/other.sl",
        "public struct Widget { size: i32 }\npublic func helper() {}\n",
    );
    let main_uri = file_uri(&scratch, "main.sl");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 1, 4);
    let labels = completion_labels(&response);
    assert!(!labels.contains(&"Widget"), "{response}");
    assert!(!labels.contains(&"helper"), "{response}");

    let text = "func main() {\n    Widget\n}\n";
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": text,
            }
        }),
    );
    let hover = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 1, "character": 8},
        }),
    );
    assert!(hover["result"].is_null(), "{hover}");
    finish(&mut client, 4);
}

#[test]
fn self_receiver_shorthand_and_concrete_self_reach_every_handler() {
    const SOURCE: &str = "struct Counter { hits: i32, limit: i32 }\n\
        enum Mode { Idle, Busy(i32) }\n\
        impl Counter {\n\
          func read(self) -> i32 { self.hits }\n\
          func bump(*mut self) -> Self { Self { hits: (*self).hits } }\n\
          func at(value: i32) -> Self { Self { hits: value } }\n\
          func empty() -> Self { Self {  } }\n\
          func build() -> Self { Self::at(3) }\n\
          func helper() -> Self { Self { hits: 0 } }\n\
        }\n\
        impl Mode {\n\
          func idle() -> Self { Self::Idle }\n\
          func code(self: *Self) -> i32 { match *self { Self::Idle => 0, Self::Busy(value) => value } }\n\
        }\n";
    let scratch = Scratch::new("self-receiver");
    scratch.file("main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    let initialize = client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {"completionItem": {"snippetSupport": true}},
                "signatureHelp": {"contextSupport": true}
            }
        }),
        json!(null),
    );
    let legend = &initialize["result"]["capabilities"]["semanticTokensProvider"]["legend"];
    let token_types = legend["tokenTypes"].as_array().expect("token types");
    let parameter_type = token_types
        .iter()
        .position(|value| value == "parameter")
        .expect("a parameter token type") as u32;
    let type_type = token_types
        .iter()
        .position(|value| value == "type")
        .expect("a type token type") as u32;
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let self_usage = position_of(SOURCE, "self.hits", 0);
    let definition = client.request(
        2,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(self_usage),
        }),
    );
    assert_eq!(definition["result"]["uri"], json!(main_uri), "{definition}");
    assert_eq!(
        definition["result"]["range"]["start"],
        at(position_of(SOURCE, "self) -> i32", 0)),
        "{definition}"
    );
    let self_hover = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(self_usage),
        }),
    );
    let value = self_hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown contents");
    assert!(value.contains("self"), "{value}");
    assert!(value.to_lowercase().contains("parameter"), "{value}");

    let self_call = position_of(SOURCE, "Self::at(3)", 0);
    let self_definition = client.request(
        4,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(self_call),
        }),
    );
    assert_eq!(
        self_definition["result"]["range"]["start"]["line"],
        json!(0),
        "{self_definition}"
    );
    assert_eq!(
        self_definition["result"]["uri"],
        json!(main_uri),
        "{self_definition}"
    );
    let self_hover = client.request(
        5,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(self_call),
        }),
    );
    let value = self_hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown contents");
    assert!(value.contains("Counter"), "{value}");

    let literal = position_of(SOURCE, "Self {  }", 0);
    let completion = request_completion(&mut client, 6, &main_uri, literal.0, literal.1 + 7);
    let labels = completion_labels(&completion);
    assert!(labels.contains(&"hits"), "{completion}");
    assert!(labels.contains(&"limit"), "{completion}");

    let parameter = position_of(SOURCE, "func helper()", 0);
    let snippet_completion = request_completion(
        &mut client,
        7,
        &main_uri,
        parameter.0,
        parameter.1 + "func helper(".len() as u32,
    );
    let snippets: Vec<&str> = snippet_completion["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["textEdit"]["newText"].as_str())
        .collect();
    assert!(snippets.contains(&"*${1:self}"), "{snippet_completion}");
    assert!(snippets.contains(&"*mut ${1:self}"), "{snippet_completion}");

    let call_site = position_of(SOURCE, "Self::at(", 0);
    let signature = request_signature_help(
        &mut client,
        8,
        &main_uri,
        (call_site.0, call_site.1 + "Self::at(".len() as u32),
    );
    let label = signature["result"]["signatures"][0]["label"]
        .as_str()
        .unwrap_or_else(|| panic!("the Self call has a signature: {signature}"));
    assert!(label.contains("at(value: i32)"), "{signature}");

    let (tokens, next) = request_tokens(&mut client, &main_uri, 9);
    let decoded = decode_tokens(
        tokens["result"]["data"]
            .as_array()
            .expect("semantic token data"),
    );
    let receiver = position_of(SOURCE, "self) -> i32", 0);
    assert!(
        decoded.iter().any(|token| {
            (token.0, token.1, token.2, token.3) == (receiver.0, receiver.1, 4, parameter_type)
        }),
        "the shorthand receiver is a parameter: {decoded:?}"
    );
    assert!(
        decoded.iter().any(|token| {
            (token.0, token.1, token.2, token.3) == (self_call.0, self_call.1, 4, type_type)
        }),
        "the real Self is a type: {decoded:?}"
    );
    finish(&mut client, next);
}

fn request_completion(client: &mut Client, id: i64, uri: &str, line: u32, character: u32) -> Value {
    client.request(
        id,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
        }),
    )
}

fn completion_labels(response: &Value) -> Vec<&str> {
    response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("completion answers a list: {response}"))
        .iter()
        .filter_map(|item| item["label"].as_str())
        .collect()
}

#[test]
fn completion_is_advertised_with_trigger_characters() {
    let scratch = Scratch::new("completion-capabilities");
    scratch.file("main.sl", "func main() {}\n");
    let mut client = Client::start();
    let initialize = client.initialize_at(1, &scratch.uri());
    let completion = &initialize["result"]["capabilities"]["completionProvider"];
    assert_eq!(completion["resolveProvider"], json!(true), "{initialize}");
    assert_eq!(
        completion["triggerCharacters"],
        json!([".", ":", "@"]),
        "{initialize}"
    );
    finish(&mut client, 2);
}

#[test]
fn completion_returns_ranked_items_with_edits_and_snippets() {
    let scratch = Scratch::new("completion-items");
    let source = "func helper() -> i32 { 1 }\nfunc main() {\n  let local = 1;\n  \n}\n";
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {
                        "snippetSupport": true,
                        "labelDetailsSupport": true,
                        "documentationFormat": ["markdown"]
                    }
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 3, 2);
    let labels = completion_labels(&response);
    assert!(labels.contains(&"local"), "{response}");
    assert!(labels.contains(&"helper"), "{response}");
    assert!(labels.contains(&"len"), "{response}");
    assert!(labels.contains(&"if"), "{response}");
    let items = response["result"]["items"].as_array().expect("items");
    let local = items
        .iter()
        .find(|item| item["label"] == "local")
        .expect("the local is offered");
    assert_eq!(local["kind"], json!(6), "the local is a variable: {local}");
    assert_eq!(
        local["textEdit"]["range"],
        json!({
            "start": {"line": 3, "character": 2},
            "end": {"line": 3, "character": 2},
        }),
        "{local}"
    );
    assert_eq!(local["textEdit"]["newText"], "local");
    let helper = items
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered");
    assert!(
        local["sortText"].as_str().unwrap_or("") < helper["sortText"].as_str().unwrap_or(""),
        "the local ranks before the module function: {local} / {helper}"
    );
    assert_eq!(
        helper["labelDetails"]["description"], "function · root",
        "{helper}"
    );
    assert_eq!(helper["detail"], "func helper() -> i32", "{helper}");
    let snippet = items
        .iter()
        .find(|item| item["label"] == "match" && item["kind"] == json!(15))
        .expect("the match snippet is offered");
    assert_eq!(snippet["insertTextFormat"], json!(2), "{snippet}");
    assert!(
        snippet["textEdit"]["newText"]
            .as_str()
            .is_some_and(|text| text.contains("$0")),
        "{snippet}"
    );
    assert_eq!(response["result"]["isIncomplete"], json!(false));

    let status = client.request(3, "seal/status", json!({}));
    let status = &status["result"]["completion"];
    assert_eq!(status["enable"], json!(true), "{status}");
    assert_eq!(status["snippets"], json!(true), "{status}");
    assert_eq!(status["resolve"], json!(true), "{status}");
    assert!(
        status["requests"].as_u64().is_some_and(|count| count >= 1),
        "{status}"
    );
    assert!(
        status["items"].as_u64().is_some_and(|count| count > 0),
        "{status}"
    );
    finish(&mut client, 4);
}

#[test]
fn completion_offers_stdlib_associated_functions_and_macros() {
    let scratch = Scratch::new("completion-stdlib");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file(
        "src/main.sl",
        "func main() {\n  let text = String::\n  let value = matc\n}\n",
    );
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {"snippetSupport": true}
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The first request pays for the standard library's semantic snapshot;
    // the completion deadline may cancel it while it warms the cache.
    let _ = request_completion(&mut client, 2, &main_uri, 1, 21);
    let constructors = request_completion(&mut client, 3, &main_uri, 1, 21);
    let new = constructors["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the constructor request answers a list: {constructors}"))
        .iter()
        .find(|item| item["label"] == "new")
        .unwrap_or_else(|| panic!("String:: offers new: {constructors}"));
    assert_eq!(new["textEdit"]["newText"], json!("new($0)"), "{new}");
    assert_eq!(new["insertTextFormat"], json!(2), "{new}");

    let macros = request_completion(&mut client, 4, &main_uri, 2, 18);
    let matches = macros["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the macro request answers a list: {macros}"))
        .iter()
        .find(|item| item["label"] == "matches")
        .unwrap_or_else(|| panic!("the stdlib macro is offered: {macros}"));
    assert_eq!(
        matches["textEdit"]["newText"],
        json!("matches!($0)"),
        "{matches}"
    );
    finish(&mut client, 5);
}

#[test]
fn completion_offers_trait_impl_methods_of_the_stdlib() {
    let scratch = Scratch::new("completion-clone");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file(
        "src/main.sl",
        "func main(text: *str, values: *[i32]) {\n  text.\n  values.\n}\n",
    );
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {"snippetSupport": true}
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The first request pays for the standard library's semantic snapshot;
    // the completion deadline may cancel it while it warms the cache.
    let _ = request_completion(&mut client, 2, &main_uri, 1, 7);
    let text = request_completion(&mut client, 3, &main_uri, 1, 7);
    let clone = text["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the text request answers a list: {text}"))
        .iter()
        .find(|item| item["label"] == "clone")
        .unwrap_or_else(|| panic!("a *str offers clone: {text}"));
    assert_eq!(clone["textEdit"]["newText"], json!("clone($0)"), "{clone}");

    let values = request_completion(&mut client, 4, &main_uri, 2, 9);
    let labels = values["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the slice request answers a list: {values}"))
        .iter()
        .map(|item| item["label"].clone())
        .collect::<Vec<_>>();
    assert!(
        labels.contains(&json!("hash")),
        "a *[i32] offers hash: {labels:?}"
    );
    finish(&mut client, 5);
}

#[test]
fn a_stdlib_supermacro_answers_signature_help_and_hover() {
    let scratch = Scratch::new("stdlib-supermacro-signature");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    const SOURCE: &str = "func main() {\n  println!(\"hi\");\n}\n";
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"signatureHelp": {"contextSupport": true}},
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The standard library's facts come from the compiled package, not from
    // the workspace, so this is the whole chain end to end: the declaration's
    // signature reaches the editor through the protocol.
    let (line, character) = position_of(SOURCE, "println!(", 0);
    let params = json!({
        "textDocument": {"uri": main_uri},
        "position": at((line, character + "println!(".len() as u32)),
    });
    let _ = client.request(2, "textDocument/signatureHelp", params.clone());
    let help = client.request(3, "textDocument/signatureHelp", params);
    assert_eq!(
        help["result"]["signatures"][0]["label"],
        json!("println!(message: format?, args: expr*, fields: field*)"),
        "{help}"
    );

    let hover = client.request(
        4,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "println!", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(
        value.contains("macro println(message: format?, args: expr*, fields: field*)"),
        "{value}"
    );
    finish(&mut client, 5);
}

#[test]
fn a_supermacro_signature_answers_through_the_protocol() {
    const SOURCE: &str = "@supermacro(signature(message: str, args: expr*))\nfunc greet(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  Outcome::Ok(Expansion::of(quote_text(\"0\")))\n}\nfunc helper() -> i32 { 0 }\n\npublic func main() -> i32 {\n  greet!(\"hi\", helper()) as i32\n}\n";
    let (_scratch, mut client, main_uri) = macro_client("supermacro-signature", SOURCE);

    // The first request pays for the standard library's semantic snapshot;
    // the signature deadline may cancel it while it warms the cache.
    let (line, character) = position_of(SOURCE, "helper()", 1);
    let params = json!({
        "textDocument": {"uri": main_uri},
        "position": at((line, character + 2)),
    });
    let _ = client.request(2, "textDocument/signatureHelp", params.clone());
    let help = client.request(3, "textDocument/signatureHelp", params);
    let signature = &help["result"]["signatures"][0];
    let label = signature["label"]
        .as_str()
        .unwrap_or_else(|| panic!("the shape is answered: {help}"));
    assert_eq!(label, "greet!(message: str, args: expr*)");
    assert_eq!(help["result"]["activeParameter"], json!(1), "{help}");

    let hover = client.request(
        4,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "greet!", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(
        value.contains("macro greet(message: str, args: expr*)"),
        "{value}"
    );
    finish(&mut client, 5);
}

#[test]
fn a_format_hole_offers_the_calls_fields_through_the_protocol() {
    const SOURCE: &str = "@supermacro(signature(template: format, args: field*))\nfunc show(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  Outcome::Ok(Expansion::of(quote_text(\"0\")))\n}\n\npublic func main() -> i32 {\n  show!(\"total {}\", total = 1) as i32\n}\n";
    let (_scratch, mut client, main_uri) = macro_client("supermacro-format-hole", SOURCE);

    let (line, character) = position_of(SOURCE, "total {}", 0);
    let _ = request_completion(&mut client, 2, &main_uri, line, character + 6);
    let hole = request_completion(&mut client, 3, &main_uri, line, character + 7);
    let labels = completion_labels(&hole);
    assert!(
        labels.contains(&"total"),
        "the call's field label is offered in the hole: {hole}"
    );
    finish(&mut client, 4);
}

/// A derive that adds two methods to `User`, and a real function that calls
/// one of them.
///
/// `probe_USER` gives hover and completion a position inside generated code;
/// `use_it` gives goto definition a target inside a generated document.
const GENERATED_SOURCE: &str = "use std::supermacro::DeriveInput;\nuse std::supermacro::Expansion;\nuse std::supermacro::ImplBuilder;\nuse std::supermacro::Items;\nuse std::supermacro::Outcome;\nuse std::supermacro::failed;\nuse std::supermacro::items;\nuse std::supermacro::ok;\n\n@supermacro(form = derive, capabilities(emit))\nfunc mark_USER(input: DeriveInput) -> Outcome<Items> {\n  let _ = input;\n  let builder = ImplBuilder::new(quote_text(\"User\"));\n  let _ = builder.self_type(quote_text(\"User\"));\n  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { 7 }\"));\n  let _ = builder.item(quote_text(\"func call_USER(self: *User) -> i32 { self.probe_USER() }\"));\n  let decl = match builder.build() {\n    Result::Ok(decl) => decl,\n    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }\n  };\n  let list = items();\n  let _ = list.push(decl);\n  ok(Expansion::of(list.to_tokens()))\n}\n\n@derive(mark_USER)\npublic struct User { id: i32 }\n\npublic func use_it(user: *User) -> i32 { user.probe_USER() }\n";

/// Requests the code lenses of `uri`, retrying once for a cold database.
fn request_lenses(client: &mut Client, uri: &str) -> Value {
    let params = json!({"textDocument": {"uri": uri}});
    let _ = client.request(2, "textDocument/codeLens", params.clone());
    client.request(3, "textDocument/codeLens", params)
}

/// Returns the address of the only generated document of `uri`.
fn generated_uri(client: &mut Client, uri: &str) -> String {
    let lens = request_lenses(client, uri);
    let lenses = lens["result"]
        .as_array()
        .unwrap_or_else(|| panic!("the lens request answers a list: {lens}"));
    assert_eq!(lenses.len(), 1, "the file has one macro call: {lens}");
    let command = &lenses[0]["command"];
    assert_eq!(command["title"], json!("Show expansion"));
    assert_eq!(command["command"], json!("seal.showExpansion"));
    command["arguments"][0]["uri"]
        .as_str()
        .unwrap_or_else(|| panic!("the lens carries an address: {lens}"))
        .to_owned()
}

#[test]
fn a_macro_call_offers_the_document_it_produced() {
    let (_scratch, mut client, main_uri) = macro_client("expansion-lens", GENERATED_SOURCE);

    // The first request pays for the macro host of the standard library; the
    // lens deadline may cancel it while it warms the database.
    let params = json!({"textDocument": {"uri": main_uri}});
    let _ = client.request(2, "textDocument/codeLens", params.clone());
    let lens = client.request(3, "textDocument/codeLens", params);
    let lenses = lens["result"]
        .as_array()
        .unwrap_or_else(|| panic!("the lens request answers a list: {lens}"));
    assert_eq!(lenses.len(), 1, "the file has one macro call: {lens}");
    let lens = &lenses[0];
    let command = &lens["command"];
    assert_eq!(command["title"], json!("Show expansion"), "{lens}");
    assert_eq!(command["command"], json!("seal.showExpansion"), "{lens}");
    let (line, character) = position_of(GENERATED_SOURCE, "@derive(mark_USER)", 0);
    assert_eq!(
        lens["range"]["start"],
        at((line, character)),
        "the lens starts at the attribute that ran: {lens}"
    );

    // The client returns the argument unchanged, and the answer names the
    // document and the text the macro printed.
    let argument = command["arguments"][0].clone();
    let document = client.request(4, "seal/expansionDocument", argument);
    let result = &document["result"];
    let name = result["name"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer names the document: {document}"));
    assert!(
        name.contains("expansion of") && name.contains("src/main.sl:"),
        "the name points at the call that produced the document: {name}"
    );
    let text = result["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer carries the text: {document}"));
    assert!(
        text.contains("func probe_USER"),
        "the text is the printed expansion: {text:?}"
    );

    // An address this revision never handed out answers `null` instead of a
    // document the revision does not have.
    let stale = client.request(
        5,
        "seal/expansionDocument",
        json!({"uri": format!("seal-expansion:/{}/?at=0:0", "src/main.sl")}),
    );
    assert!(stale["result"].is_null(), "{stale}");
    finish(&mut client, 6);
}

#[test]
fn editor_features_answer_inside_a_generated_document() {
    let (_scratch, mut client, main_uri) = macro_client("generated-document", GENERATED_SOURCE);
    let uri = generated_uri(&mut client, &main_uri);
    assert!(uri.starts_with("seal-expansion:"), "{uri}");
    let document = client.request(4, "seal/expansionDocument", json!({"uri": uri}));
    let text = document["result"]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer carries the text: {document}"))
        .to_owned();

    // Hover inside the generated method names the method and the expansion.
    let (line, character) = position_of(&text, "probe_USER", 0);
    let hover = client.request(
        5,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": uri},
            "position": at((line, character + 1)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("probe_USER"), "{value}");
    assert!(
        value.contains("**Generated in:**"),
        "the hover names the expansion: {value}"
    );

    // Completion after `self . ` inside a generated body offers the generated
    // method.
    let (line, character) = position_of(&text, "self . probe_USER", 0);
    let completion = client.request(
        6,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": uri},
            "position": at((line, character + "self . ".len() as u32)),
        }),
    );
    let labels = completion_labels(&completion);
    assert!(
        labels.contains(&"probe_USER"),
        "completion inside generated code offers the generated method: {labels:?}"
    );

    // Definition from a real function follows the generated method back to
    // the template line that wrote it, which is the line the author can edit.
    let (line, character) = position_of(GENERATED_SOURCE, "user.probe_USER", 0);
    let definition = client.request(
        7,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((line, character + "user.".len() as u32)),
        }),
    );
    let location = &definition["result"];
    assert_eq!(
        location["uri"],
        json!(main_uri),
        "the target is the real file: {definition}"
    );
    let (template_line, _) = position_of(GENERATED_SOURCE, "quote_text(\"func probe_USER", 0);
    assert_eq!(
        location["range"]["start"]["line"],
        json!(template_line),
        "the target is the template line that wrote the method: {definition}"
    );
    finish(&mut client, 8);
}

#[test]
fn a_body_macro_call_offers_the_document_it_produced() {
    const SOURCE: &str = "@supermacro\nfunc call_answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  Outcome::Ok(Expansion::of(quote_text(\"answer()\")))\n}\npublic func answer() -> i32 { 42 }\npublic func main() -> i32 { call_answer!() }\n";
    let (_scratch, mut client, main_uri) = macro_client("body-expansion-lens", SOURCE);
    let uri = generated_uri(&mut client, &main_uri);
    assert!(uri.starts_with("seal-expansion:"), "{uri}");

    let document = client.request(4, "seal/expansionDocument", json!({"uri": uri}));
    let text = document["result"]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer carries the text: {document}"))
        .to_owned();
    assert!(
        text.contains("answer"),
        "the text is the printed body expansion: {text:?}"
    );

    let (line, character) = position_of(&text, "answer", 0);
    let hover = client.request(
        5,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": uri},
            "position": at((line, character + 1)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("answer"), "{value}");
    assert!(
        value.contains("**Generated in:**"),
        "the hover names the body expansion: {value}"
    );
    finish(&mut client, 6);
}

#[test]
fn a_stale_nested_address_answers_null() {
    let (_scratch, mut client, main_uri) = macro_client("nested-address", GENERATED_SOURCE);
    let outer = generated_uri(&mut client, &main_uri);
    assert!(outer.starts_with("seal-expansion:"), "{outer}");

    // A nested address names a call in a generated document. No revision
    // handed this one out, so it answers `null` instead of the outer text,
    // and the outer address still answers its own text.
    let nested = format!("{outer};40:0");
    let document = client.request(4, "seal/expansionDocument", json!({"uri": nested}));
    assert!(document["result"].is_null(), "{document}");
    let outer_document = client.request(5, "seal/expansionDocument", json!({"uri": outer}));
    assert!(
        outer_document["result"]["text"].is_string(),
        "the outer address still answers: {outer_document}"
    );
    finish(&mut client, 6);
}

#[test]
fn a_supermacro_declaration_answers_every_editor_feature() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  let expansion = Expansion::of(quote_text(\"42\"));\n  let _ = expansion.tokens();\n  Outcome::Ok(expansion)\n}\nfunc main() -> i32 {\n  answer!() as i32\n}\n@supermacro\nfunc pending(input: Invocation) -> ";
    let scratch = Scratch::new("supermacro-editor");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"signatureHelp": {"contextSupport": true}},
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let symbols = client.request(
        2,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let answer = symbols["result"]
        .as_array()
        .expect("an array of symbols")
        .iter()
        .find(|symbol| symbol["name"] == "answer")
        .unwrap_or_else(|| panic!("the macro is outlined: {symbols}"));
    assert_eq!(answer["kind"], 19, "a macro symbol: {answer}");

    let hover = client.request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "answer", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Kind:** macro"), "{value}");
    assert!(value.contains("**Form:** bang"), "{value}");
    assert!(value.contains("**Mode:** Expr"), "{value}");

    let (line, character) = position_of(SOURCE, "input: ", 0);
    let _ = request_completion(&mut client, 4, &main_uri, line, character + 7);
    let signature = request_completion(&mut client, 5, &main_uri, line, character + 7);
    let labels = completion_labels(&signature);
    for name in ["Invocation", "TokenStream", "MacroInput", "Path"] {
        assert!(
            labels.contains(&name),
            "the macro prelude type {name} is offered in the signature: {signature}"
        );
    }

    let (line, character) = position_of(SOURCE, "let _ = ", 0);
    let _ = request_completion(&mut client, 6, &main_uri, line, character + 8);
    let body = request_completion(&mut client, 7, &main_uri, line, character + 8);
    let labels = completion_labels(&body);
    for name in [
        "Expansion",
        "Outcome",
        "quote_text",
        "parse_expr",
        "token_len",
        "ok",
        "failed",
        "budget",
    ] {
        assert!(
            labels.contains(&name),
            "the macro prelude offers {name}: {body}"
        );
    }

    let definition = client.request(
        8,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "quote_text", 0)),
        }),
    );
    assert!(
        !definition["result"].is_null(),
        "the prelude name reaches its declaration: {definition}"
    );

    let (line, character) = position_of(SOURCE, "input.tokens", 0);
    let instance = request_completion(&mut client, 9, &main_uri, line, character + 6);
    let labels = completion_labels(&instance);
    assert!(
        labels.contains(&"tokens"),
        "an Invocation method is offered after a dot: {instance}"
    );

    let (line, character) = position_of(SOURCE, "input.tokens().len", 0);
    let chained = request_completion(&mut client, 10, &main_uri, line, character + 15);
    let labels = completion_labels(&chained);
    for name in ["len", "is_empty", "to_text"] {
        assert!(
            labels.contains(&name),
            "a TokenStream method {name} is offered after a chain: {chained}"
        );
    }

    let (line, character) = position_of(SOURCE, "expansion.tokens", 0);
    let expansion_instance = request_completion(&mut client, 11, &main_uri, line, character + 10);
    let labels = completion_labels(&expansion_instance);
    assert!(
        labels.contains(&"tokens"),
        "an Expansion method is offered after a dot: {expansion_instance}"
    );

    let (line, character) = position_of(SOURCE, "Outcome::", 0);
    let outcome = request_completion(&mut client, 12, &main_uri, line, character + 9);
    let labels = completion_labels(&outcome);
    assert!(
        labels.contains(&"Ok"),
        "the Outcome variants are offered after `::`: {outcome}"
    );

    let (line, character) = position_of(SOURCE, "Expansion::", 0);
    let expansion = request_completion(&mut client, 13, &main_uri, line, character + 11);
    let labels = completion_labels(&expansion);
    assert!(
        labels.contains(&"of"),
        "Expansion::of is offered after `::`: {expansion}"
    );

    let names = request_completion(&mut client, 14, &main_uri, 8, 8);
    names["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the macro name request answers a list: {names}"))
        .iter()
        .find(|item| {
            item["label"] == "answer"
                && item["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("supermacro"))
        })
        .unwrap_or_else(|| panic!("the supermacro name is offered: {names}"));

    let type_definition = client.request(
        15,
        "textDocument/typeDefinition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "input.tokens", 0)),
        }),
    );
    assert!(
        !type_definition["result"].is_null(),
        "the macro parameter type reaches its declaration: {type_definition}"
    );

    let hover = client.request(
        16,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "answer!()", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Kind:** macro"), "{value}");
    assert!(value.contains("**Invocation:**"), "{value}");

    let definition = client.request(
        17,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "answer!()", 0)),
        }),
    );
    assert_eq!(definition["result"]["uri"], json!(main_uri), "{definition}");
    assert_eq!(
        definition["result"]["range"]["start"]["line"],
        json!(1),
        "{definition}"
    );

    let (line, character) = position_of(SOURCE, "answer!(", 0);
    let help = request_signature_help(&mut client, 18, &main_uri, (line, character + 8));
    let signature = &help["result"]["signatures"][0];
    assert!(
        signature["label"].as_str() == Some("answer!(tokens)"),
        "a macro that states no shape takes raw tokens: {help}"
    );
    assert_eq!(help["result"]["activeParameter"], json!(0), "{help}");

    let (tokens, next) = request_tokens(&mut client, &main_uri, 19);
    let decoded = decode_tokens(
        tokens["result"]["data"]
            .as_array()
            .expect("semantic token data"),
    );
    for (line, start, length) in [(1, 5, 6), (8, 2, 6)] {
        assert!(
            decoded.iter().any(|token| token.0 == line
                && token.1 == start
                && token.2 == length
                && token.3 == 9),
            "the macro name is a macro token at {line}:{start}: {decoded:?}"
        );
    }

    let hints = client.request(
        next,
        "textDocument/inlayHint",
        json!({
            "textDocument": {"uri": main_uri},
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": 8, "character": 20},
            },
        }),
    );
    assert!(hints["result"].is_array(), "{hints}");

    let actions = client.request(
        next + 1,
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": main_uri},
            "range": {
                "start": {"line": 2, "character": 2},
                "end": {"line": 2, "character": 14},
            },
            "context": {"diagnostics": []},
        }),
    );
    assert!(actions["result"].is_array(), "{actions}");

    let marker = "pending(input: Invocation) -> ";
    let (line, character) = position_of(SOURCE, marker, 0);
    let pending = request_completion(
        &mut client,
        next + 2,
        &main_uri,
        line,
        character + marker.len() as u32,
    );
    let labels = completion_labels(&pending);
    for name in ["Invocation", "Outcome", "Expr", "Decl", "Ty"] {
        assert!(
            labels.contains(&name),
            "the unfinished signature offers {name}: {pending}"
        );
    }

    finish(&mut client, next + 3);
}

#[test]
fn a_supermacro_body_answers_inlay_hints() {
    const SOURCE: &str = "func add(left: i32, right: i32) -> i32 { left + right }\nfunc identity<T>(value: T) -> T { value }\n\n@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let total = add(1, 2);\n  let inferred = identity(total);\n  let callback = |value: i32| { value + total };\n  let _ = callback(1);\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let (_scratch, mut client, main_uri) = macro_client("supermacro-inlay", SOURCE);
    let range = full_range(SOURCE);
    let hints = request_hints(&mut client, 2, &main_uri, range);
    let labels = hint_labels(&hints);
    assert!(
        hints.iter().any(|hint| hint["label"] == ": i32"),
        "an unannotated local has a type hint: {hints:?}"
    );
    for parameter in ["left:", "right:"] {
        assert!(
            labels.contains(&parameter),
            "the call has a {parameter} parameter hint: {hints:?}"
        );
    }
    assert!(
        labels.contains(&"::<i32>"),
        "the generic call has an argument hint: {hints:?}"
    );
    assert!(
        labels.contains(&"-> i32"),
        "the closure has a non-unit return hint: {hints:?}"
    );
    finish(&mut client, 3);
}

#[test]
fn a_supermacro_attribute_argument_completion_answers_every_catalog() {
    let cases = [
        (
            "@supermacro(\nfunc answer() {}\n",
            "@supermacro(",
            &["api", "capabilities", "budget", "form", "helper"][..],
        ),
        (
            "@supermacro(capabilities(query, ))\nfunc answer() {}\n",
            "capabilities(query, ",
            &["emit", "source", "config", "env"][..],
        ),
        (
            "@supermacro(budget())\nfunc answer() {}\n",
            "budget(",
            &["steps", "heap_bytes"][..],
        ),
        (
            "@supermacro(form = )\nfunc answer() {}\n",
            "form = ",
            &["bang", "attribute", "derive"][..],
        ),
    ];
    for (index, (source, marker, expected)) in cases.into_iter().enumerate() {
        let (_scratch, mut client, main_uri) =
            macro_client(&format!("supermacro-catalog-{index}"), source);
        let (line, character) = position_of(source, marker, 0);
        let response = request_completion(
            &mut client,
            2,
            &main_uri,
            line,
            character + marker.len() as u32,
        );
        let labels = completion_labels(&response);
        for name in expected {
            assert!(
                labels.contains(name),
                "{name} is offered in {marker:?}: {response}"
            );
        }
        if marker.starts_with("capabilities(") {
            assert!(
                !labels.contains(&"query"),
                "the already written capability is hidden: {response}"
            );
        }
        finish(&mut client, 3);
    }
}

#[test]
fn a_supermacro_attribute_inside_helper_offers_the_helper_snippet() {
    const SOURCE: &str = "@supermacro(helper())\nfunc answer() {}\n";
    let (_scratch, mut client, main_uri) = macro_client("supermacro-helper", SOURCE);
    let (line, character) = position_of(SOURCE, "helper(", 0);
    let response = request_completion(
        &mut client,
        2,
        &main_uri,
        line,
        character + "helper(".len() as u32,
    );
    let helper = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("completion answers a list: {response}"))
        .iter()
        .find(|item| item["label"] == "helper")
        .unwrap_or_else(|| panic!("the helper snippet is offered: {response}"));
    assert_eq!(helper["insertTextFormat"], json!(2), "{helper}");
    assert_eq!(helper["textEdit"]["newText"], json!("@$0"), "{helper}");
    finish(&mut client, 3);
}

#[test]
fn a_supermacro_declaration_keeps_hover_signature_and_tokens_green() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { answer!() as i32 }\n";
    let (_scratch, mut client, main_uri) = macro_client("supermacro-matrix", SOURCE);
    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "answer", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Kind:** macro"), "{value}");
    assert!(value.contains("**Form:** bang"), "{value}");

    let (line, character) = position_of(SOURCE, "answer!(", 0);
    let help = request_signature_help(&mut client, 3, &main_uri, (line, character + 8));
    assert!(
        help["result"]["signatures"][0]["label"].as_str() == Some("answer!(tokens)"),
        "{help}"
    );

    let (tokens, next) = request_tokens(&mut client, &main_uri, 4);
    let decoded = decode_tokens(
        tokens["result"]["data"]
            .as_array()
            .expect("semantic token data"),
    );
    assert!(
        decoded.iter().any(|token| token.0 == 1 && token.3 == 9),
        "the macro declaration has a macro token: {decoded:?}"
    );
    finish(&mut client, next + 1);
}

/// Starts a client on a project whose `src/main.sl` is `source`.
fn macro_client(name: &str, source: &str) -> (Scratch, Client, String) {
    macro_client_with(name, &[("src/main.sl", source)])
}

/// Starts a client on a project with the given files; returns the main URI.
fn macro_client_with(name: &str, files: &[(&str, &str)]) -> (Scratch, Client, String) {
    let scratch = Scratch::new(name);
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    for (path, source) in files {
        scratch.file(path, source);
    }
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {"completionItem": {"snippetSupport": true}},
                "signatureHelp": {"contextSupport": true},
                "inlayHint": {},
            },
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    (scratch, client, main_uri)
}

const DERIVE_IMPORTS: &str = "use std::supermacro::DeriveInput;\nuse std::supermacro::Expansion;\nuse std::supermacro::Items;\nuse std::supermacro::Outcome;\nuse std::supermacro::ok;\nuse std::supermacro::stream::TokenStream;\n";
const ATTRIBUTE_IMPORTS: &str = "use std::supermacro::AttributeInput;\nuse std::supermacro::Expansion;\nuse std::supermacro::Items;\nuse std::supermacro::Outcome;\nuse std::supermacro::ok;\nuse std::supermacro::stream::TokenStream;\n";

fn derive_macro_source(name: &str, arguments: &str) -> String {
    format!(
        "{DERIVE_IMPORTS}@supermacro(form = derive, {arguments}capabilities(emit))\npublic func {name}(input: DeriveInput) -> Outcome<Items> {{\n  let _ = input;\n  ok(Expansion::of(TokenStream::from_handle(token_empty())))\n}}\n"
    )
}

fn attribute_macro_source(name: &str, arguments: &str) -> String {
    format!(
        "{ATTRIBUTE_IMPORTS}@supermacro(form = attribute, {arguments}capabilities(emit))\npublic func {name}(input: AttributeInput) -> Outcome<Items> {{\n  let _ = input;\n  ok(Expansion::of(TokenStream::from_handle(token_empty())))\n}}\n"
    )
}

fn attribute_completion(
    name: &str,
    source: &str,
    marker: &str,
    cursor: u32,
    expected: &[&str],
    absent: &[&str],
) {
    let (_scratch, mut client, main_uri) = macro_client(name, source);
    let (line, character) = position_of(source, marker, 0);
    let response = request_completion(&mut client, 2, &main_uri, line, character + cursor);
    let labels = completion_labels(&response);
    for label in expected {
        assert!(
            labels.contains(label),
            "{label} is offered after {marker:?}: {response}"
        );
    }
    for label in absent {
        assert!(
            !labels.contains(label),
            "{label} is not offered after {marker:?}: {response}"
        );
    }
    finish(&mut client, 3);
}

#[test]
fn a_derive_attribute_suggests_project_imported_and_prelude_macros() {
    let imported = format!(
        "module app::other;\n{}",
        derive_macro_source("ImportedDerive", "")
    );
    let local = derive_macro_source("LocalDerive", "");
    let source = format!(
        "use app::other::ImportedDerive;\n{local}@derive(Clone, )\nstruct Item {{ id: i64 }}\n"
    );
    let (_scratch, mut client, main_uri) = macro_client_with(
        "derive-completion",
        &[("src/other.sl", &imported), ("src/main.sl", &source)],
    );
    let (line, character) = position_of(&source, "@derive(Clone, ", 0);
    let response = request_completion(
        &mut client,
        2,
        &main_uri,
        line,
        character + "@derive(Clone, ".len() as u32,
    );
    let labels = completion_labels(&response);
    for name in [
        "Copy",
        "Default",
        "PartialEq",
        "Eq",
        "PartialOrd",
        "Ord",
        "Hash",
        "LocalDerive",
        "ImportedDerive",
    ] {
        assert!(
            labels.contains(&name),
            "the derive {name} is offered: {response}"
        );
    }
    assert!(
        !labels.contains(&"Clone"),
        "the already written derive is hidden: {response}"
    );
    let local = response["result"]["items"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|item| item["label"] == "LocalDerive")
        .unwrap_or_else(|| panic!("LocalDerive is offered: {response}"));
    assert!(
        local["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("supermacro · derive · Items")),
        "{local}"
    );
    finish(&mut client, 3);
}

#[test]
fn a_derive_attribute_suggests_glob_imported_macros() {
    let globbed = format!(
        "module app::globs;\n{}",
        derive_macro_source("GlobDerive", "")
    );
    let source = "use app::globs::*;\n@derive()\nstruct Item { id: i64 }\n";
    let (_scratch, mut client, main_uri) = macro_client_with(
        "derive-glob-completion",
        &[("src/globs.sl", &globbed), ("src/main.sl", source)],
    );
    let (line, character) = position_of(source, "@derive()", 0);
    let response = request_completion(
        &mut client,
        2,
        &main_uri,
        line,
        character + "@derive(".len() as u32,
    );
    let labels = completion_labels(&response);
    for name in ["GlobDerive", "Clone"] {
        assert!(
            labels.contains(&name),
            "the glob-imported derive {name} is offered: {response}"
        );
    }
    finish(&mut client, 3);
}

#[test]
fn a_derive_attribute_filters_by_the_typed_prefix() {
    let local = derive_macro_source("LocalDerive", "");
    let source = format!("{local}@derive(Clo)\nstruct Item {{ id: i64 }}\n");
    attribute_completion(
        "derive-prefix",
        &source,
        "@derive(Clo",
        "@derive(Clo".len() as u32,
        &["Clone"],
        &["Copy", "Default", "LocalDerive"],
    );
}

#[test]
fn an_attribute_name_suggests_custom_attribute_macros_but_not_derives() {
    let source = format!(
        "{}@\nstruct Item {{ id: i64 }}\n",
        attribute_macro_source("shape", "")
    );
    attribute_completion(
        "attribute-name",
        &source,
        "@\nstruct Item",
        1,
        &["test", "derive", "shape"],
        &["Clone", "item_helper"],
    );
}

#[test]
fn an_attribute_name_suggests_helpers_for_the_target_its_macro_covers() {
    let local = derive_macro_source("check", "helper(@item_tag, member_tag), ");
    let item_source = format!("{local}@\n@derive(check)\nstruct Item {{ id: i64 }}\n");
    attribute_completion(
        "derive-item-helper",
        &item_source,
        "@\n@derive(check)",
        1,
        &["item_tag"],
        &["member_tag"],
    );
    let member_source = format!("{local}@derive(check)\nstruct Item {{\n  @\n  id: i64,\n}}\n");
    attribute_completion(
        "derive-member-helper",
        &member_source,
        "@\n  id: i64",
        1,
        &["member_tag"],
        &["item_tag"],
    );
}

#[test]
fn a_standard_derive_helper_is_offered_on_an_enum_variant() {
    let source = "@derive(Default)\nenum Mode {\n  First,\n  @\n  Second,\n}\n";
    attribute_completion(
        "derive-default-helper",
        source,
        "@\n  Second",
        1,
        &["default"],
        &[],
    );
}

#[test]
fn an_attribute_macro_suggests_its_item_and_member_helpers() {
    let macro_source = attribute_macro_source("shape", "helper(@item_tag, member_tag), ");
    let item_source = format!("{macro_source}@\n@shape\nstruct Item {{ id: i64 }}\n");
    attribute_completion(
        "attribute-macro-item-helper",
        &item_source,
        "@\n@shape",
        1,
        &["shape", "item_tag"],
        &["member_tag"],
    );
    let member_source = format!("{macro_source}@shape\nstruct Item {{\n  @\n  id: i64,\n}}\n");
    attribute_completion(
        "attribute-macro-member-helper",
        &member_source,
        "@\n  id: i64",
        1,
        &["member_tag"],
        &["item_tag"],
    );
}

#[test]
fn a_completion_after_the_first_deadline_retries_and_still_answers() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().;\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-chain-c7");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start_with_env(&[
        ("SEAL_LSP_TEST_COMPLETION_DELAY_MS", "250"),
        ("SEAL_LSP_TEST_COMPLETION_DEADLINE_MS", "100"),
    ]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "input.tokens().", 0);
    let body = request_completion(&mut client, 2, &main_uri, line, character + 15);
    assert!(
        body.get("error").is_none(),
        "the cold retry after the first deadline keeps the answer: {body}"
    );
    let labels = completion_labels(&body);
    for name in ["len", "is_empty", "to_text"] {
        assert!(
            labels.contains(&name),
            "the TokenStream method {name} is offered after the retry: {body}"
        );
    }
    finish(&mut client, 3);
}

#[test]
fn an_explicit_cancel_of_a_slow_completion_wins_over_the_retry() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().;\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-chain-cancel");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start_with_env(&[
        ("SEAL_LSP_TEST_COMPLETION_DELAY_MS", "250"),
        ("SEAL_LSP_TEST_COMPLETION_DEADLINE_MS", "100"),
    ]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "input.tokens().", 0);
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/completion",
        "params": {
            "textDocument": {"uri": main_uri},
            "position": {"line": line, "character": character + 15}
        }
    }));
    let mut next = 3;
    loop {
        let status = client.request(next, "seal/status", json!({}));
        if status["result"]["inFlight"].as_u64().unwrap_or(0) > 0 {
            break;
        }
        next += 1;
    }
    client.notify("$/cancelRequest", json!({"id": 2}));
    let response = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    assert_eq!(
        response["error"]["code"],
        json!(-32800),
        "the explicit cancel answers request cancelled: {response}"
    );
    finish(&mut client, next + 1);
}

#[test]
fn shutdown_cancels_an_in_flight_request_and_answers_it_once() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().;\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-chain-shutdown");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start_with_env(&[("SEAL_LSP_TEST_COMPLETION_DELAY_MS", "250")]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "input.tokens().", 0);
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/completion",
        "params": {
            "textDocument": {"uri": main_uri},
            "position": {"line": line, "character": character + 15}
        }
    }));
    let mut next = 3;
    loop {
        let status = client.request(next, "seal/status", json!({}));
        if status["result"]["inFlight"].as_u64().unwrap_or(0) > 0 {
            break;
        }
        next += 1;
    }
    next += 1;
    let shutdown = client.request(next, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    let response = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    assert_eq!(
        response["error"]["code"],
        json!(-32800),
        "shutdown cancels the in-flight request: {response}"
    );
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
}

#[test]
fn identical_concurrent_completions_share_one_build() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().;\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-chain-coalesce");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start_with_env(&[
        ("SEAL_LSP_TEST_COMPLETION_DELAY_MS", "250"),
        ("SEAL_LSP_TEST_COMPLETION_DEADLINE_MS", "100"),
    ]);
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "input.tokens().", 0);
    let params = json!({
        "textDocument": {"uri": main_uri},
        "position": {"line": line, "character": character + 15}
    });
    for id in [2, 3] {
        client.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/completion",
            "params": params
        }));
    }
    let first = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    let second = client.wait_for(|message| message.get("id") == Some(&json!(3)));
    for response in [&first, &second] {
        assert!(
            response.get("error").is_none(),
            "the completion succeeds: {response}"
        );
        let labels = completion_labels(response);
        assert!(labels.contains(&"len"), "{response}");
    }
    let status = client.request(4, "seal/status", json!({}));
    let coalesced = status["result"]["completion"]["coalesced"]
        .as_u64()
        .expect("the status reports coalesced completion requests");
    assert!(
        coalesced >= 1,
        "the identical request joined the first build: {status}"
    );
    finish(&mut client, 5);
}

#[test]
fn a_macro_body_member_chain_answers_before_the_next_token() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().;\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-chain");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "input.tokens().", 0);
    let body = request_completion(&mut client, 2, &main_uri, line, character + 15);
    let labels = completion_labels(&body);
    for name in ["len", "is_empty", "to_text"] {
        assert!(
            labels.contains(&name),
            "the TokenStream method {name} is offered on an incomplete chain: {body}"
        );
    }
    finish(&mut client, 3);
}

#[test]
fn a_macro_body_offers_the_static_methods_of_prelude_types() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = Attribute::from_handle(0);\n  let _ = Const::from_handle(0);\n  let _ = Context::from_handle(0);\n  let _ = Cursor::from_handle(0);\n  let _ = Def::from_handle(0);\n  let _ = Diagnostic::from_handle(0);\n  let _ = Token::from_handle(0);\n  let _ = TokenStream::from_handle(0);\n  let _ = std::supermacro::Node::from_handle(0);\n  let _ = std::supermacro::ty::Ty::from_handle(0);\n  let node = std::supermacro::Node::from_handle(0);\n  let _ = node.handle();\n  let ty = std::supermacro::ty::Ty::from_handle(0);\n  let _ = ty.name();\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-statics");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let mut id = 2;
    for ty in [
        "Attribute",
        "Const",
        "Context",
        "Cursor",
        "Def",
        "Diagnostic",
        "Token",
        "TokenStream",
    ] {
        let marker = format!("{ty}::");
        let (line, character) = position_of(SOURCE, &marker, 0);
        let body = request_completion(
            &mut client,
            id,
            &main_uri,
            line,
            character + marker.len() as u32,
        );
        id += 1;
        let labels = completion_labels(&body);
        assert!(
            labels.contains(&"from_handle"),
            "{ty}::from_handle is offered: {body}"
        );
    }
    let (line, character) = position_of(SOURCE, "node.handle", 0);
    let node_methods = request_completion(&mut client, id, &main_uri, line, character + 5);
    id += 1;
    let labels = completion_labels(&node_methods);
    for name in ["handle", "kind", "text", "children"] {
        assert!(
            labels.contains(&name),
            "a Node method {name} is offered after a dot: {node_methods}"
        );
    }

    let (line, character) = position_of(SOURCE, "ty.name", 0);
    let ty_methods = request_completion(&mut client, id, &main_uri, line, character + 3);
    id += 1;
    let labels = completion_labels(&ty_methods);
    for name in ["name", "layout", "is_copy", "to_stream"] {
        assert!(
            labels.contains(&name),
            "a resolved Ty method {name} is offered after a dot: {ty_methods}"
        );
    }

    for marker in ["std::supermacro::Node::", "std::supermacro::ty::Ty::"] {
        let (line, character) = position_of(SOURCE, marker, 0);
        let body = request_completion(
            &mut client,
            id,
            &main_uri,
            line,
            character + marker.len() as u32,
        );
        id += 1;
        let labels = completion_labels(&body);
        assert!(
            labels.contains(&"from_handle"),
            "{marker}from_handle is offered: {body}"
        );
    }
    finish(&mut client, id);
}

#[test]
fn a_macro_body_completes_modules_from_the_macro_prelude() {
    const SOURCE: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = budget::remaining_steps();\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\nfunc main() -> i32 { 0 }\n";
    let scratch = Scratch::new("supermacro-module");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let (line, character) = position_of(SOURCE, "budget::", 0);
    let body = request_completion(&mut client, 2, &main_uri, line, character + 8);
    let labels = completion_labels(&body);
    for name in ["remaining_steps", "remaining_heap", "remaining_host_calls"] {
        assert!(
            labels.contains(&name),
            "the macro-prelude module offers {name}: {body}"
        );
    }
    finish(&mut client, 3);
}

#[test]
fn completion_after_a_tuple_variant_constructor_uses_the_enum() {
    let scratch = Scratch::new("completion-variant-receiver");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main() {\n  let value = Some(10).\n}\n");
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The first request pays for the standard library's semantic snapshot.
    let _ = request_completion(&mut client, 2, &main_uri, 1, 23);
    let response = request_completion(&mut client, 3, &main_uri, 1, 23);
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the variant request answers a list: {response}"));
    assert!(
        items.iter().any(|item| item["label"] == "is_some"),
        "Some(10). offers the Option methods: {response}"
    );
    assert!(
        !items.iter().any(|item| item["label"] == "0"),
        "the receiver is not a tuple: {response}"
    );
    finish(&mut client, 4);
}

#[test]
fn completion_after_a_str_value_includes_the_stdlib_impl_methods() {
    let scratch = Scratch::new("completion-str-impl");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main(text: *str) {\n  text.\n}\n");
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The first request pays for the standard library's semantic snapshot.
    let _ = request_completion(&mut client, 2, &main_uri, 1, 7);
    let response = request_completion(&mut client, 3, &main_uri, 1, 7);
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the str request answers a list: {response}"));
    let trim = items
        .iter()
        .find(|item| item["label"] == "trim")
        .unwrap_or_else(|| panic!("the core impl str methods are offered: {response}"));
    assert!(
        trim["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("method of str")),
        "the item describes the impl owner: {trim}"
    );
    finish(&mut client, 4);
}

#[test]
fn completion_after_a_primitive_path_includes_the_stdlib_trait_impls() {
    let scratch = Scratch::new("completion-primitive-associated");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main() {\n  i32::\n}\n");
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The first request pays for the standard library's semantic snapshot.
    let _ = request_completion(&mut client, 2, &main_uri, 1, 7);
    let response = request_completion(&mut client, 3, &main_uri, 1, 7);
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the primitive request answers a list: {response}"));
    let default = items
        .iter()
        .find(|item| item["label"] == "default")
        .unwrap_or_else(|| panic!("the core Default impl is offered: {response}"));
    assert!(
        default["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("associated function of i32")),
        "the item describes the impl owner: {default}"
    );
    finish(&mut client, 4);
}

#[test]
fn completion_after_a_primitive_path_includes_numeric_constants() {
    let scratch = Scratch::new("completion-primitive-constants");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", "func main() {\n  u8::\n}\n");
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let _ = request_completion(&mut client, 2, &main_uri, 1, 6);
    let response = request_completion(&mut client, 3, &main_uri, 1, 6);
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the primitive request answers a list: {response}"));
    for expected in ["MIN", "MAX", "BITS", "min_value", "max_value"] {
        assert!(
            items.iter().any(|item| item["label"] == expected),
            "u8::{expected} is offered: {response}"
        );
    }
    let minimum = items
        .iter()
        .find(|item| item["label"] == "MIN")
        .expect("u8::MIN is offered");
    assert_eq!(minimum["kind"], 21, "u8::MIN keeps the constant kind");
    assert!(
        minimum["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("u8")),
        "u8::MIN keeps its type: {minimum}"
    );
    finish(&mut client, 4);
}

#[test]
fn a_client_without_snippet_support_gets_plain_text_items() {
    let scratch = Scratch::new("completion-plain");
    scratch.file("main.sl", "func main() {\n  \n}\n");
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let response = request_completion(&mut client, 2, &main_uri, 1, 2);
    let items = response["result"]["items"].as_array().expect("items");
    assert!(
        items
            .iter()
            .all(|item| item["insertTextFormat"] != json!(2)),
        "no item is a snippet: {response}"
    );
    assert!(
        items.iter().all(|item| item["kind"] != json!(15)),
        "no snippet item is offered: {response}"
    );
    finish(&mut client, 3);
}

#[test]
fn a_client_without_label_details_gets_the_description_folded_into_detail() {
    let scratch = Scratch::new("completion-labels");
    scratch.file("main.sl", "func helper() {}\nfunc main() {\n  \n}\n");
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let response = request_completion(&mut client, 2, &main_uri, 2, 2);
    let helper = response["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered");
    assert_eq!(
        helper["detail"], "func helper() — function · root",
        "{helper}"
    );
    assert!(
        helper.get("labelDetails").is_none_or(Value::is_null),
        "{helper}"
    );
    finish(&mut client, 3);
}

#[test]
fn completion_ranges_use_the_negotiated_encoding() {
    let scratch = Scratch::new("completion-encoding");
    let line = "  let crab = \"🦀\"; hel";
    let source = format!("func helper() {{}}\nfunc main() {{\n{line}\n}}\n");
    scratch.file("main.sl", &source);
    let main_uri = file_uri(&scratch, "main.sl");
    let utf8 = line.find("hel").expect("the prefix") as u32;
    let utf16 = line[..utf8 as usize].encode_utf16().count() as u32;

    for (encoding, character) in [("utf-8", utf8), ("utf-16", utf16)] {
        let mut client = Client::start();
        client.initialize_with_capabilities(
            1,
            &scratch.uri(),
            json!({"general": {"positionEncodings": [encoding]}}),
            json!(null),
        );
        client.notify("initialized", json!({}));
        wait_for_sweep(&mut client);
        let response = request_completion(&mut client, 2, &main_uri, 2, character + 3);
        let helper = response["result"]["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["label"] == "helper")
            .expect("the module function is offered");
        assert_eq!(
            helper["textEdit"]["range"]["start"],
            json!({"line": 2, "character": character}),
            "{encoding}: {response}"
        );
        assert_eq!(
            helper["textEdit"]["range"]["end"],
            json!({"line": 2, "character": character + 3}),
            "{encoding}: {response}"
        );
        finish(&mut client, 3);
    }
}

#[test]
fn completion_answers_an_empty_list_for_an_unknown_document() {
    let scratch = Scratch::new("completion-unknown");
    scratch.file("main.sl", "func main() {}\n");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    for uri in [
        "untitled:main.sl".to_owned(),
        file_uri(&scratch, "missing.sl"),
    ] {
        let response = request_completion(&mut client, 2, &uri, 0, 0);
        assert_eq!(response["result"]["items"], json!([]), "{uri}: {response}");
        assert_eq!(response["result"]["isIncomplete"], json!(false));
    }
    finish(&mut client, 3);
}

#[test]
fn completion_can_be_disabled_by_configuration() {
    let scratch = Scratch::new("completion-disabled");
    scratch.file("main.sl", "func main() {\n  \n}\n");
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_options(
        1,
        &scratch.uri(),
        json!({"seal": {"completion": {"enable": false, "maxItems": 50}}}),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let response = request_completion(&mut client, 2, &main_uri, 1, 2);
    assert_eq!(response["result"]["items"], json!([]), "{response}");
    assert_eq!(response["result"]["isIncomplete"], json!(false));
    let status = client.request(3, "seal/status", json!({}));
    assert_eq!(status["result"]["completion"]["enable"], json!(false));
    assert_eq!(status["result"]["completion"]["maxItems"], json!(50));
    finish(&mut client, 4);
}

#[test]
fn completion_clamps_a_position_outside_the_document() {
    let scratch = Scratch::new("completion-position");
    scratch.file("main.sl", "func main() {}\n");
    let main_uri = file_uri(&scratch, "main.sl");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    let response = client.request(
        2,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": main_uri},
            "position": {"line": 99, "character": 0},
        }),
    );
    let range = &response["result"]["items"][0]["textEdit"]["range"];
    assert_eq!(
        range["start"],
        json!({"line": 1, "character": 0}),
        "{response}"
    );
    assert_eq!(
        range["end"],
        json!({"line": 1, "character": 0}),
        "{response}"
    );
    finish(&mut client, 3);
}

#[test]
fn completion_repeats_a_request_from_the_revision_cache() {
    let scratch = Scratch::new("completion-cache");
    let source = "func helper() {}\nfunc main() {\n  let alpha = 1;\n  \n}\n";
    scratch.file("main.sl", source);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": source,
            }
        }),
    );

    let first = request_completion(&mut client, 2, &main_uri, 3, 2);
    assert!(completion_labels(&first).contains(&"alpha"), "{first}");
    let status = client.request(3, "seal/status", json!({}));
    let hits_before = status["result"]["completion"]["cacheHits"]
        .as_u64()
        .expect("a counter");
    assert_eq!(hits_before, 0, "the first request is a miss: {status}");

    let second = request_completion(&mut client, 4, &main_uri, 3, 2);
    assert_eq!(
        completion_labels(&second),
        completion_labels(&first),
        "the cached answer is the same list"
    );
    let status = client.request(5, "seal/status", json!({}));
    let completion = &status["result"]["completion"];
    assert_eq!(completion["cacheHits"], json!(1), "{status}");
    assert_eq!(completion["cacheEntries"], json!(1), "{status}");

    let edited = "func helper() {}\nfunc main() {\n  let bravo = 2;\n  \n}\n";
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": edited}],
        }),
    );
    let edited_result = request_completion(&mut client, 6, &main_uri, 3, 2);
    let labels = completion_labels(&edited_result);
    assert!(
        labels.contains(&"bravo"),
        "the new revision answers: {edited_result}"
    );
    assert!(!labels.contains(&"alpha"), "no stale name: {edited_result}");
    let status = client.request(7, "seal/status", json!({}));
    assert_eq!(
        status["result"]["completion"]["cacheHits"],
        json!(hits_before + 1),
        "a new revision is a miss: {status}"
    );

    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let status = client.request(8, "seal/status", json!({}));
    assert_eq!(
        status["result"]["completion"]["cacheEntries"],
        json!(0),
        "closing the document drops its results: {status}"
    );
    finish(&mut client, 9);
}

fn completion_storm_source(value: &str) -> String {
    let mut source = String::from("func helper() {}\n");
    for index in 0..60 {
        source.push_str(&format!(
            "func filler{index}(x: i32) -> i32 {{ x + {index} }}\n"
        ));
    }
    source.push_str(&format!(
        "func main() {{\n  let alpha = {value};\n  hel\n}}\n"
    ));
    source
}

#[test]
fn completion_never_answers_a_typing_storm_with_stale_empty_data() {
    let scratch = Scratch::new("completion-storm");
    let initial = completion_storm_source("1");
    scratch.file("main.sl", &initial);
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": initial,
            }
        }),
    );
    wait_for_sweep(&mut client);
    let warm = request_completion(&mut client, 2, &main_uri, 63, 5);
    assert!(completion_labels(&warm).contains(&"helper"), "{warm}");

    for edit in 0..50 {
        let value = if edit % 2 == 0 { "2" } else { "1" };
        client.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": main_uri, "version": edit + 2},
                "contentChanges": [{"text": completion_storm_source(value)}],
            }),
        );
    }

    // Both requests start on the revision the first half installed; the second
    // half keeps moving the host while the tasks run.
    for id in [900, 901] {
        client.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/completion",
            "params": {
                "textDocument": {"uri": main_uri},
                "position": {"line": 63, "character": 5},
            },
        }));
    }
    client.notify("$/cancelRequest", json!({"id": 901}));
    for edit in 50..100 {
        let value = if edit % 2 == 0 { "2" } else { "1" };
        client.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": main_uri, "version": edit + 2},
                "contentChanges": [{"text": completion_storm_source(value)}],
            }),
        );
    }

    let storm = client.wait_for(|message| message.get("id") == Some(&json!(900)));
    if let Some(error) = storm.get("error") {
        assert!(
            matches!(error["code"].as_i64(), Some(-32800) | Some(-32801)),
            "{storm}"
        );
    } else {
        assert!(
            !completion_labels(&storm).is_empty(),
            "a transient empty answer: {storm}"
        );
    }
    let cancelled = client.wait_for(|message| message.get("id") == Some(&json!(901)));
    assert!(
        !cancelled["result"]["items"]
            .as_array()
            .is_some_and(|items| items.is_empty()),
        "a cancelled request never answers an empty list: {cancelled}"
    );

    let settled = request_completion(&mut client, 902, &main_uri, 63, 5);
    let labels = completion_labels(&settled);
    assert!(
        labels.contains(&"helper"),
        "the settled revision answers: {settled}"
    );
    finish(&mut client, 903);
}

#[test]
fn completion_resolve_returns_the_declaration_docs() {
    let scratch = Scratch::new("completion-resolve");
    scratch.file(
        "main.sl",
        "/// Adds one.\nfunc helper(value: i32) -> i32 { value }\nfunc main() {\n  \n}\n",
    );
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {
                        "labelDetailsSupport": true,
                        "resolveSupport": {"properties": ["documentation"]}
                    }
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 3, 2);
    let helper = response["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered")
        .clone();
    assert!(helper.get("data").is_some(), "{helper}");
    assert!(
        helper.get("documentation").is_none_or(Value::is_null),
        "docs arrive on resolve: {helper}"
    );

    let resolved = client.request(3, "completionItem/resolve", helper);
    assert_eq!(resolved["result"]["label"], "helper", "{resolved}");
    let docs = &resolved["result"]["documentation"];
    assert_eq!(docs["kind"], "markdown", "{resolved}");
    assert!(
        docs["value"]
            .as_str()
            .is_some_and(|value| value.contains("Adds one.")),
        "{resolved}"
    );

    let status = client.request(4, "seal/status", json!({}));
    assert_eq!(status["result"]["completion"]["resolved"], json!(1));
    finish(&mut client, 5);
}

#[test]
fn a_plaintext_client_receives_plain_documentation() {
    let scratch = Scratch::new("completion-plaintext");
    scratch.file(
        "main.sl",
        "/// Adds **one** and [a link](https://example.com).\n///\n/// ```seal\n/// func value()\n/// ```\nfunc helper() {}\nfunc main() {\n  \n}\n",
    );
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {
                        "documentationFormat": ["plaintext"],
                        "resolveSupport": {"properties": ["documentation"]}
                    }
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 7, 2);
    let helper = response["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered")
        .clone();
    let resolved = client.request(3, "completionItem/resolve", helper);
    let docs = &resolved["result"]["documentation"];
    assert_eq!(docs["kind"], "plaintext", "{resolved}");
    let value = docs["value"].as_str().expect("the docs are text");
    assert!(value.contains("Adds one"), "{resolved}");
    assert!(!value.contains("```"), "{resolved}");
    assert!(!value.contains("**"), "{resolved}");
    assert!(!value.contains("https://"), "{resolved}");
    finish(&mut client, 4);
}

#[test]
fn a_client_without_resolve_support_gets_inline_docs() {
    let scratch = Scratch::new("completion-inline");
    scratch.file(
        "main.sl",
        "/// The local docs.\nfunc helper() {}\nfunc main() {\n  \n}\n",
    );
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {"documentationFormat": ["markdown"]}
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 3, 2);
    let helper = response["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered");
    assert!(
        helper.get("data").is_none_or(Value::is_null),
        "a client without resolve gets no data: {helper}"
    );
    assert!(
        helper["documentation"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("The local docs.")),
        "{helper}"
    );
    finish(&mut client, 3);
}

#[test]
fn a_resolve_request_after_an_edit_still_answers() {
    let scratch = Scratch::new("completion-resolve-edit");
    scratch.file(
        "main.sl",
        "/// Stable docs.\nfunc helper() {}\nfunc main() {\n  \n}\n",
    );
    let main_uri = file_uri(&scratch, "main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "completion": {
                    "completionItem": {
                        "resolveSupport": {"properties": ["documentation"]}
                    }
                }
            }
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    let response = request_completion(&mut client, 2, &main_uri, 3, 2);
    let helper = response["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["label"] == "helper")
        .expect("the module function is offered")
        .clone();

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{
                "text": "/// Stable docs.\nfunc helper() {}\nfunc main() {\n  // note\n}\n"
            }],
        }),
    );
    let resolved = client.request(3, "completionItem/resolve", helper);
    assert!(
        resolved["result"]["documentation"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("Stable docs.")),
        "{resolved}"
    );
    finish(&mut client, 4);
}

/// The source of a call whose second argument is being typed.
const SIGNATURE_CALL: &str = "/// Adds two numbers.
func add(left: i32, right: i32) -> i32 {
    left
}

func main() {
    let total = add(1, );
    total;
}
";

/// The position of the caret inside `add(1, )`, after the comma.
const SIGNATURE_CALL_POSITION: (u32, u32) = (6, 23);

/// The capabilities of a client that negotiates every signature-help option.
fn signature_capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-8"]},
        "textDocument": {
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": {"labelOffsetSupport": true},
                    "activeParameterSupport": true,
                },
                "contextSupport": true,
            }
        }
    })
}

/// Asks for signature help at a position in an open document.
fn request_signature_help(client: &mut Client, id: i64, uri: &str, position: (u32, u32)) -> Value {
    request_signature_help_with_context(
        client,
        id,
        uri,
        position,
        json!({"triggerKind": 1, "isRetrigger": false}),
    )
}

/// Asks for signature help with an explicit trigger context.
fn request_signature_help_with_context(
    client: &mut Client,
    id: i64,
    uri: &str,
    (line, character): (u32, u32),
    context: Value,
) -> Value {
    client.request(
        id,
        "textDocument/signatureHelp",
        json!({
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
            "context": context,
        }),
    )
}

#[test]
fn signature_help_is_answered_with_offsets_and_an_active_parameter() {
    let scratch = Scratch::new("signature");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(1, &scratch.uri(), signature_capabilities(), json!(null));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );
    // The semantic facts of the open file are computed by the sweep; a call
    // made before it finishes would run against a cold database.
    wait_for_sweep(&mut client);

    let response = request_signature_help(&mut client, 2, &main_uri, SIGNATURE_CALL_POSITION);
    let result = &response["result"];
    let signature = &result["signatures"][0];
    assert_eq!(
        signature["label"], "func add(left: i32, right: i32) -> i32",
        "{response}"
    );
    assert_eq!(result["activeParameter"], 1, "{response}");
    assert_eq!(result["activeSignature"], 0, "{response}");
    assert_eq!(
        signature["parameters"],
        json!([
            {"label": [9, 18]},
            {"label": [20, 30]},
        ]),
        "{response}"
    );
    assert!(
        signature["documentation"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("Adds two numbers.")),
        "{response}"
    );
    assert_eq!(signature["documentation"]["kind"], "markdown", "{response}");

    finish(&mut client, 3);
}

#[test]
fn signature_help_respects_the_client_capabilities() {
    let scratch = Scratch::new("signature-plain");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );
    wait_for_sweep(&mut client);

    let response = request_signature_help(&mut client, 2, &main_uri, SIGNATURE_CALL_POSITION);
    let signature = &response["result"]["signatures"][0];
    assert_eq!(
        signature["parameters"],
        json!([{"label": "left: i32"}, {"label": "right: i32"}]),
        "a client without offsets gets the text: {response}"
    );
    assert_eq!(
        signature["documentation"]["kind"], "plaintext",
        "{response}"
    );
    assert_eq!(response["result"]["activeParameter"], 1, "{response}");
    assert_eq!(
        signature["activeParameter"],
        Value::Null,
        "a client without per-signature support gets only the top-level index: {response}"
    );

    finish(&mut client, 3);
}

#[test]
fn signature_help_is_null_outside_a_call() {
    let scratch = Scratch::new("signature-none");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(1, &scratch.uri(), signature_capabilities(), json!(null));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );

    // The declaration of `add` names no call, and a position past the end of
    // the file has nothing to show either.
    let declaration = request_signature_help(&mut client, 2, &main_uri, (2, 6));
    assert!(declaration["result"].is_null(), "{declaration}");
    let past_end = request_signature_help(&mut client, 3, &main_uri, (400, 0));
    assert!(past_end["result"].is_null(), "{past_end}");

    finish(&mut client, 4);
}

#[test]
fn signature_help_can_be_disabled() {
    let scratch = Scratch::new("signature-off");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        signature_capabilities(),
        json!({"seal": {"signatureHelp": {"enable": false}}}),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );

    let response = request_signature_help(&mut client, 2, &main_uri, SIGNATURE_CALL_POSITION);
    assert!(response["result"].is_null(), "{response}");
    let status = client.request(3, "seal/status", json!({}));
    assert_eq!(
        status["result"]["signatureHelp"]["enabled"], false,
        "{status}"
    );
    assert_eq!(status["result"]["signatureHelp"]["requests"], 1, "{status}");

    finish(&mut client, 4);
}

#[test]
fn the_status_reports_signature_help() {
    let scratch = Scratch::new("signature-status");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(1, &scratch.uri(), signature_capabilities(), json!(null));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );
    wait_for_sweep(&mut client);
    request_signature_help(&mut client, 2, &main_uri, SIGNATURE_CALL_POSITION);

    let status = client.request(3, "seal/status", json!({}));
    let section = &status["result"]["signatureHelp"];
    assert_eq!(section["requests"], 1, "{status}");
    assert_eq!(section["signatures"], 1, "{status}");
    assert_eq!(section["labelOffsets"], true, "{status}");
    assert_eq!(section["markdown"], true, "{status}");
    assert!(section["lastMs"].is_u64(), "{status}");
    assert_eq!(section["deadlineExpired"], false, "{status}");
    let cancellation = &status["result"]["cancellation"];
    for field in [
        "cancelledRequests",
        "staleResults",
        "droppedResults",
        "deadlineExpirations",
        "serverCancelled",
    ] {
        assert!(
            cancellation[field].is_u64(),
            "cancellation.{field} is reported: {status}"
        );
    }
    for histogram in ["queueWait", "lockWait", "cancelObservation"] {
        let summary = &cancellation[histogram];
        assert!(summary["count"].is_u64(), "{histogram}: {status}");
        assert!(summary["p95Ns"].is_u64(), "{histogram}: {status}");
        assert!(summary["maxNs"].is_u64(), "{histogram}: {status}");
        let metrics_histogram = &status["result"]["metrics"]["histograms"][histogram];
        assert!(metrics_histogram["count"].is_u64(), "{histogram}: {status}");
        assert!(
            metrics_histogram["buckets"]
                .as_array()
                .is_some_and(|buckets| buckets.len() == 12),
            "{histogram}: {status}"
        );
        assert!(metrics_histogram["p95Ns"].is_u64(), "{histogram}: {status}");
    }

    finish(&mut client, 4);
}

const AMBIGUOUS_CALL: &str = "trait Draw {\n    func draw(self: *Self, paint: i32) -> i32 { paint }\n}\n\ntrait Paint {\n    func draw(self: *Self, colour: i32) -> i32 { colour }\n}\n\nfunc use<T>(value: *T) {\n    value.draw(1, );\n}\n";

/// The position of the caret inside `value.draw(1, )`, after the comma.
const AMBIGUOUS_CALL_POSITION: (u32, u32) = (9, 17);

#[test]
fn a_signature_help_retrigger_keeps_the_selected_signature() {
    let scratch = Scratch::new("signature-retrigger");
    scratch.file("main.sl", AMBIGUOUS_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(1, &scratch.uri(), signature_capabilities(), json!(null));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": AMBIGUOUS_CALL,
            }
        }),
    );
    wait_for_sweep(&mut client);

    // The receiver's type is unknown, so both traits answer and the first
    // arity-compatible one is selected.
    let response = request_signature_help(&mut client, 2, &main_uri, AMBIGUOUS_CALL_POSITION);
    let signatures = response["result"]["signatures"]
        .as_array()
        .expect("the call has signatures");
    assert_eq!(signatures.len(), 2, "{response}");
    assert_eq!(response["result"]["activeSignature"], 0, "{response}");

    // A retrigger echoes the previous answer; the selected signature must not
    // jump back to the first one.
    let retrigger = request_signature_help_with_context(
        &mut client,
        3,
        &main_uri,
        AMBIGUOUS_CALL_POSITION,
        json!({
            "triggerKind": 2,
            "isRetrigger": true,
            "activeSignatureHelp": {
                "signatures": [
                    {"label": signatures[0]["label"], "parameters": []},
                    {"label": signatures[1]["label"], "parameters": []},
                ],
                "activeSignature": 1,
                "activeParameter": 0,
            },
        }),
    );
    assert_eq!(retrigger["result"]["activeSignature"], 1, "{retrigger}");

    finish(&mut client, 4);
}

#[test]
fn invalid_signature_help_params_are_a_request_error() {
    let scratch = Scratch::new("signature-params");
    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));

    let response = client.request(2, "textDocument/signatureHelp", json!({}));
    assert_eq!(response["error"]["code"], -32602, "{response}");

    finish(&mut client, 3);
}

#[test]
fn a_cancelled_signature_help_request_is_answered_once() {
    let scratch = Scratch::new("signature-cancel");
    scratch.file("main.sl", SIGNATURE_CALL);
    let main_uri = format!("file://{}", scratch.path("main.sl").display());

    let mut client = Client::start();
    client.initialize_with_capabilities(1, &scratch.uri(), signature_capabilities(), json!(null));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SIGNATURE_CALL,
            }
        }),
    );
    client.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/signatureHelp",
        "params": {
            "textDocument": {"uri": main_uri},
            "position": {
                "line": SIGNATURE_CALL_POSITION.0,
                "character": SIGNATURE_CALL_POSITION.1,
            },
        },
    }));
    client.notify("$/cancelRequest", json!({"id": 2}));

    // The answer races the cancellation: a finished result, the degraded
    // `null` an expired budget answers, or the cancellation error, never
    // silence and never a second answer.
    let answer = client.wait_for(|message| message.get("id") == Some(&json!(2)));
    match answer.get("error") {
        Some(error) => assert!(
            matches!(error["code"].as_i64(), Some(-32800) | Some(-32801)),
            "{answer}"
        ),
        None => assert!(
            answer["result"].is_null()
                || answer["result"]["signatures"]
                    .as_array()
                    .is_some_and(|signatures| !signatures.is_empty()),
            "{answer}"
        ),
    }
    client.assert_no_match(Duration::from_millis(200), |message| {
        message.get("id") == Some(&json!(2))
    });

    finish(&mut client, 3);
}

/// Returns the protocol position of the `occurrence`-th `needle` in `source`.
fn position_of(source: &str, needle: &str, occurrence: usize) -> (u32, u32) {
    let mut search = 0usize;
    let mut seen = 0usize;
    loop {
        let found = search
            + source[search..]
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is in the fixture"));
        if seen == occurrence {
            let line = u32::try_from(source[..found].matches('\n').count()).expect("small");
            let line_start = source[..found].rfind('\n').map_or(0, |at| at + 1);
            return (line, u32::try_from(found - line_start).expect("small"));
        }
        seen += 1;
        search = found + needle.len();
    }
}

fn at(position: (u32, u32)) -> Value {
    json!({"line": position.0, "character": position.1})
}

#[test]
fn associated_constants_reach_every_handler() {
    const SOURCE: &str = "trait Limit {\n  const MAX: i32;\n  const MIN: i32 = 0;\n  type Output;\n  func read(self: *Self) -> i32;\n}\n\nstruct Counter {\n  hits: i32,\n}\n\nimpl Limit for Counter {\n  type Output = i32;\n  const MAX: i32 = 42;\n  func read(self: *Counter) -> i32 { (*self).hits }\n}\n\nimpl Counter {\n  const SIZE: usize = 7;\n}\n\nfunc main() -> i32 {\n  Counter::MAX + Counter::SIZE as i32\n}\n";
    let scratch = Scratch::new("associated-consts");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({"general": {"positionEncodings": ["utf-8"]}}),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The outline nests the associated items of the trait and of both impls.
    let symbols = client.request(
        2,
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": main_uri}}),
    );
    let symbols = symbols["result"].as_array().expect("symbols");
    let named: Vec<&str> = symbols
        .iter()
        .filter_map(|symbol| symbol["name"].as_str())
        .collect();
    assert_eq!(
        named,
        vec![
            "Limit",
            "Counter",
            "impl Limit for Counter",
            "impl Counter",
            "main"
        ],
        "{symbols:?}"
    );
    let describe = |symbol: &Value| -> Vec<(String, u64)> {
        symbol["children"]
            .as_array()
            .unwrap_or_else(|| panic!("the owner nests its items: {symbol}"))
            .iter()
            .map(|child| {
                (
                    child["name"].as_str().expect("a name").to_owned(),
                    child["kind"].as_u64().expect("a kind"),
                )
            })
            .collect()
    };
    assert_eq!(symbols[0]["kind"], 11, "a trait stays an interface");
    assert_eq!(
        describe(&symbols[0]),
        vec![
            ("MAX".to_owned(), 14),
            ("MIN".to_owned(), 14),
            ("Output".to_owned(), 26),
            ("read".to_owned(), 12),
        ],
        "the trait lists its constants, types, and methods in source order"
    );
    assert_eq!(
        symbols[2]["kind"], 19,
        "an implementation has no closer kind"
    );
    assert_eq!(
        describe(&symbols[2]),
        vec![
            ("Output".to_owned(), 26),
            ("MAX".to_owned(), 14),
            ("read".to_owned(), 12),
        ]
    );
    assert_eq!(describe(&symbols[3]), vec![("SIZE".to_owned(), 14)]);

    // A constant declaration and a read are variables, like a free constant.
    let (tokens, next) = request_tokens(&mut client, &main_uri, 3);
    let decoded = decode_tokens(tokens["result"]["data"].as_array().expect("token data"));
    let token_at = |position: (u32, u32)| {
        decoded
            .iter()
            .find(|token| (token.0, token.1) == position)
            .copied()
    };
    let declared = token_at(position_of(SOURCE, "MAX", 1));
    assert_eq!(
        declared.map(|token| (token.2, token.3)),
        Some((3, 4)),
        "the implementation's declaration is a variable: {decoded:?}"
    );
    // A qualified associated name keeps the classifier's associated rule: a
    // call is a method and anything else is a property, exactly as an
    // associated function reference and an associated type are. Only the
    // declaration itself is a variable, like a free constant.
    let read = token_at(position_of(SOURCE, "MAX", 2));
    assert_eq!(
        read.map(|token| (token.2, token.3)),
        Some((3, 5)),
        "the read follows the associated rule: {decoded:?}"
    );

    // The read answers the kind, the type, and the value it resolves to.
    let hover = client.request(
        next,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "MAX", 2)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Kind:** associated constant"), "{value}");
    assert!(value.contains("**Type:** i32"), "{value}");
    assert!(value.contains("**Value:** 42"), "{value}");

    // Hovering the type lists the constants of its own and of its trait impl.
    let hover = client.request(
        next + 1,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "Counter", 3)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Associated constants:**"), "{value}");
    assert!(value.contains("const MAX: i32"), "{value}");
    assert!(value.contains("const SIZE: usize"), "{value}");

    // Completion after `::` offers the constants of the type.
    let (line, character) = position_of(SOURCE, "Counter::MAX", 0);
    let response = client.request(
        next + 2,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((line, character + 9)),
        }),
    );
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("completion answers a list: {response}"));
    let max = items
        .iter()
        .find(|item| item["label"] == "MAX")
        .unwrap_or_else(|| panic!("MAX is offered: {response}"));
    assert_eq!(max["kind"], 21, "a constant completion item: {max}");
    assert!(
        items.iter().any(|item| item["label"] == "SIZE"),
        "the inherent constant is offered too: {response}"
    );

    // Definition reaches every declaration, whichever owner holds it. The
    // answer is the declaration itself, one item per line in this fixture.
    for (index, (needle, occurrence)) in [("MAX", 0), ("MAX", 1), ("SIZE", 0)].iter().enumerate() {
        let position = position_of(SOURCE, needle, *occurrence);
        let response = client.request(
            next + 3 + i64::try_from(index).expect("small"),
            "textDocument/definition",
            json!({
                "textDocument": {"uri": main_uri},
                "position": at(position),
            }),
        );
        let location = &response["result"];
        assert_eq!(location["uri"], json!(main_uri), "{needle}: {response}");
        let line = SOURCE
            .lines()
            .nth(usize::try_from(position.0).expect("small"))
            .expect("the line exists");
        let indent = u32::try_from(line.len() - line.trim_start().len()).expect("small");
        let width = u32::try_from(line.trim_end().len()).expect("small");
        assert_eq!(
            location["range"],
            json!({
                "start": at((position.0, indent)),
                "end": at((position.0, width)),
            }),
            "the declaration answers itself: {response}"
        );
    }

    finish(&mut client, next + 6);
}

#[test]
fn const_generics_reach_every_handler() {
    const SOURCE: &str = "struct Buffer<const N: usize> { data: [u8; N] }\n\
func length<const N: usize>(buffer: Buffer<N>) -> usize { N }\n\
func read<const N: usize>(buffer: Buffer<N>) -> usize {\n\
  let local = N;\n\
  local\n\
}\n\
func caller(buffer: Buffer<3>) -> usize { length(buffer) }\n\
func main() -> usize { 0 }\n";
    let scratch = Scratch::new("const-generics");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_with_capabilities(
        1,
        &scratch.uri(),
        json!({
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {
                "hover": {"contentFormat": ["markdown"]},
                "inlayHint": {},
                "signatureHelp": {
                    "signatureInformation": {
                        "labelOffsetSupport": true,
                        "activeParameterSupport": true,
                    },
                    "contextSupport": true,
                },
            },
        }),
        json!(null),
    );
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);

    // The declaration and every use are semantic const parameters.
    let (tokens, next) = request_tokens(&mut client, &main_uri, 2);
    let decoded = decode_tokens(tokens["result"]["data"].as_array().expect("token data"));
    let token_at = |position: (u32, u32)| {
        decoded
            .iter()
            .find(|token| (token.0, token.1) == position)
            .copied()
    };
    let declaration_position = position_of(SOURCE, "const N: usize", 0);
    let declaration_position = (declaration_position.0, declaration_position.1 + 6);
    let declaration = token_at(declaration_position);
    assert_eq!(
        declaration.map(|token| token.3),
        Some(17),
        "the declaration is a const parameter: {decoded:?}"
    );
    assert!(
        declaration.is_some_and(|token| token.4 & 2 != 0 && token.4 & 4 != 0),
        "the declaration is a definition and readonly: {decoded:?}"
    );
    let field_position = position_of(SOURCE, "[u8; N]", 0);
    let field_position = (field_position.0, field_position.1 + 5);
    let field = token_at(field_position);
    assert_eq!(
        field.map(|token| (token.3, token.4)),
        Some((17, 4)),
        "the array length use is readonly const parameter: {decoded:?}"
    );
    let body_position = position_of(SOURCE, "{ N }", 0);
    let body_position = (body_position.0, body_position.1 + 2);
    let body = token_at(body_position);
    assert_eq!(
        body.map(|token| (token.3, token.4)),
        Some((17, 4)),
        "the value use is readonly const parameter: {decoded:?}"
    );

    // Hover on the declaration and on a use shows the const declaration.
    let hover = client.request(
        next,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(position_of(SOURCE, "Buffer", 0)),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("const N: usize"), "{value}");

    let hover = client.request(
        next + 1,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(field_position),
        }),
    );
    let value = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(value.contains("**Kind:** const parameter"), "{value}");
    assert!(value.contains("**Type:** usize"), "{value}");
    assert!(value.contains("const N: usize"), "{value}");

    // Definition and declaration from the use reach the parameter name.
    for (offset, method) in [
        (0, "textDocument/definition"),
        (1, "textDocument/declaration"),
    ] {
        let response = client.request(
            next + 2 + offset,
            method,
            json!({
                "textDocument": {"uri": main_uri},
                "position": at(field_position),
            }),
        );
        let location = &response["result"];
        assert_eq!(location["uri"], json!(main_uri), "{method}: {response}");
        assert_eq!(
            location["range"]["start"],
            at(declaration_position),
            "{method}: {response}"
        );
        assert_eq!(
            location["range"]["end"],
            at((declaration_position.0, declaration_position.1 + 1)),
            "{method}: {response}"
        );
    }

    // Completion offers the parameter as a value and not as a type.
    let value_position = position_of(SOURCE, "= N", 0);
    let response = client.request(
        next + 4,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((value_position.0, value_position.1 + 2)),
        }),
    );
    let items = response["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("completion answers a list: {response}"));
    let parameter = items
        .iter()
        .find(|item| item["label"] == "N")
        .unwrap_or_else(|| panic!("N is offered as a value: {response}"));
    assert_eq!(parameter["kind"], 21, "{parameter}");
    assert!(
        parameter["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("const parameter: usize")),
        "{parameter}"
    );

    let type_position = position_of(SOURCE, "buffer: Buffer<N>", 0);
    let response = client.request(
        next + 5,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((type_position.0, type_position.1 + 8)),
        }),
    );
    let labels = completion_labels(&response);
    assert!(
        !labels.contains(&"N"),
        "N is not offered as a type: {response}"
    );

    // Signature help and inlay hints show the const parameter and its argument.
    let call_position = position_of(SOURCE, "length(buffer)", 0);
    let signature = client.request(
        next + 6,
        "textDocument/signatureHelp",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((call_position.0, call_position.1 + 7)),
        }),
    );
    assert_eq!(
        signature["result"]["signatures"][0]["label"],
        json!("func length<const N: usize>(buffer: Buffer<N>) -> usize"),
        "{signature}"
    );
    let hints = request_hints(&mut client, next + 7, &main_uri, full_range(SOURCE));
    let labels = hint_labels(&hints);
    assert!(
        labels.contains(&"::<3>"),
        "the inferred const argument is hinted: {hints:?}"
    );

    finish(&mut client, next + 8);
}

#[test]
fn const_generic_diagnostics_reach_the_protocol() {
    const SOURCE: &str =
        "func size<const N: usize>() -> usize { N }\nfunc main() -> usize { size::<true>() }\n";
    let scratch = Scratch::new("const-generic-diagnostics");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SOURCE,
            }
        }),
    );
    let published = client.wait_for(|message| published_for(message, &main_uri, true));
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == json!("E3155")),
        "the type mismatch reaches the editor: {published}"
    );
    finish(&mut client, 2);
}

#[test]
fn const_generic_parameters_answer_inside_a_generated_document() {
    const SOURCE: &str = "use std::supermacro::DeriveInput;\n\
use std::supermacro::Expansion;\n\
use std::supermacro::Items;\n\
use std::supermacro::Outcome;\n\
use std::supermacro::ok;\n\
@supermacro(form = derive, capabilities(emit))\n\
func make_buffer(input: DeriveInput) -> Outcome<Items> {\n\
  let _ = input;\n\
  let node = Node::decl(quote_text(\"struct Buffer<const N: usize> { data: [u8; { N + 1 }] }\"));\n\
  let target = decl_of(node);\n\
  let list = items();\n\
  let _ = list.push(target);\n\
  ok(Expansion::of(list.to_tokens()))\n\
}\n\
@derive(make_buffer)\n\
public struct Marker { value: i32 }\n\
func main() -> i32 { 0 }\n";
    let (_scratch, mut client, main_uri) = macro_client("const-generics-generated", SOURCE);
    let uri = generated_uri(&mut client, &main_uri);
    assert!(uri.starts_with("seal-expansion:"), "{uri}");
    let document = client.request(4, "seal/expansionDocument", json!({"uri": uri}));
    let text = document["result"]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer carries the text: {document}"))
        .to_owned();

    let (line, character) = position_of(&text, "const N", 0);
    let declaration = client.request(
        5,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": uri},
            "position": at((line, character + 6)),
        }),
    );
    let value = declaration["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {declaration}"));
    assert!(value.contains("**Kind:** const parameter"), "{value}");
    assert!(value.contains("**Type:** usize"), "{value}");
    assert!(value.contains("**Generated in:**"), "{value}");

    let (line, character) = position_of(&text, "N + 1", 0);
    let use_hover = client.request(
        6,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": uri},
            "position": at((line, character)),
        }),
    );
    let value = use_hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {use_hover}"));
    assert!(value.contains("**Kind:** const parameter"), "{value}");
    assert!(value.contains("**Type:** usize"), "{value}");
    finish(&mut client, 7);
}

#[test]
fn destructuring_and_let_else_answer_every_protocol_handler() {
    const SOURCE: &str = "\
enum Maybe { Some(i32), None }
struct Point { x: i32, y: bool }
func consume((left, right): (i32, bool), Point { x, y }: Point) {}
func main(maybe: Maybe) {
  let Point { x, y } = Point { x: 1, y: true };
  let Maybe::Some(value) = maybe else {
    return;
  };
  value;
  consume((x, y), Point { x: x, y: y });
}
";
    const INVALID: &str = "\
enum Maybe { Some(i32), None }
func main(maybe: Maybe) {
  let Maybe::Some(value) = maybe;
}
";
    let scratch = Scratch::new("destructuring-protocol");
    scratch.file(
        "seal.toml",
        "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    scratch.file("src/main.sl", SOURCE);
    let main_uri = file_uri(&scratch, "src/main.sl");

    let mut client = Client::start();
    client.initialize_at(1, &scratch.uri());
    client.notify("initialized", json!({}));
    wait_for_sweep(&mut client);
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "seal",
                "version": 1,
                "text": SOURCE,
            }
        }),
    );

    let declaration_position = position_of(SOURCE, "value", 0);
    let hover = client.request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(declaration_position),
        }),
    );
    let hover_text = hover["result"]["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("markdown contents: {hover}"));
    assert!(hover_text.contains("**Kind:** local"), "{hover_text}");
    assert!(hover_text.contains("**Type:** i32"), "{hover_text}");
    assert!(
        hover_text.contains("**Mutability:** immutable"),
        "{hover_text}"
    );
    assert!(
        hover_text.contains("**Binding mode:** by value"),
        "{hover_text}"
    );

    let use_position = position_of(SOURCE, "value;", 0);
    let definition = client.request(
        3,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(use_position),
        }),
    );
    assert_eq!(definition["result"]["uri"], json!(main_uri), "{definition}");
    assert_eq!(
        definition["result"]["range"]["start"],
        at(declaration_position),
        "{definition}"
    );

    let completion_position = position_of(SOURCE, "value;", 0);
    let completion = client.request(
        4,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at(completion_position),
        }),
    );
    let labels = completion_labels(&completion);
    for label in ["x", "y", "value"] {
        assert!(labels.contains(&label), "{label}: {labels:?}");
    }

    let call_position = position_of(SOURCE, "consume((x", 0);
    let signature = client.request(
        5,
        "textDocument/signatureHelp",
        json!({
            "textDocument": {"uri": main_uri},
            "position": at((call_position.0, call_position.1 + "consume(".len() as u32)),
        }),
    );
    let label = signature["result"]["signatures"][0]["label"]
        .as_str()
        .unwrap_or_else(|| panic!("signature label: {signature}"));
    assert!(label.contains("(left, right): (i32, bool)"), "{label}");
    assert!(label.contains("Point { x, y }: Point"), "{label}");
    assert!(!label.contains("_:"), "{label}");

    let hints = request_hints(&mut client, 6, &main_uri, full_range(SOURCE));
    let labels = hint_labels(&hints);
    assert!(labels.contains(&": i32"), "{hints:?}");
    assert!(labels.contains(&": bool"), "{hints:?}");
    assert!(
        labels.iter().all(|label| !label.contains("_:")),
        "no synthetic parameter name is invented: {hints:?}"
    );

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": main_uri, "version": 2},
            "contentChanges": [{"text": INVALID}],
        }),
    );
    let published = client.wait_for(|message| published_for(message, &main_uri, true));
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    let pattern = &diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == json!("E3161"))
        .unwrap_or_else(|| panic!("E3161 reaches the editor: {published}"));
    let pattern_position = position_of(INVALID, "Maybe::Some", 0);
    assert_eq!(
        pattern["range"]["start"]["line"],
        json!(pattern_position.0),
        "{pattern}"
    );
    finish(&mut client, 7);
}
