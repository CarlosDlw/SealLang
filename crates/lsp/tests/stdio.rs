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

struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    buffered: Vec<Value>,
    reader: Option<JoinHandle<()>>,
}

impl Client {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_seal-lsp"))
            .arg("--stdio")
            .arg("--log-level")
            .arg("off")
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
        self.request(
            id,
            "initialize",
            json!({
                "processId": null,
                "capabilities": {"general": {"positionEncodings": ["utf-8"]}},
                "workspaceFolders": [{"uri": root, "name": "workspace"}],
            }),
        )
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
    assert!(value.contains("public struct Point"), "{value}");
    assert!(value.contains("A point."), "{value}");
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
    let status = client.request(3, "seal/status", json!({}));
    assert_eq!(status["result"]["primaryFiles"], 3, "{status}");

    let shutdown = client.request(4, "shutdown", json!(null));
    assert!(shutdown["result"].is_null());
    client.notify("exit", json!(null));
    assert_eq!(client.wait_exit(), Some(0));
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
