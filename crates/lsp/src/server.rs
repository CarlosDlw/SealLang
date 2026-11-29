//! The server: one main loop, one reader, one writer, and an analysis pool.
//!
//! The main loop is the only thread that mutates the virtual file system and
//! the analysis host. It applies document changes immediately, schedules
//! expensive work on the pool, routes results back, and never blocks on a
//! worker. Every request is answered exactly once, including a cancelled one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use lsp_types::{
    CancelParams, DidChangeTextDocumentParams, DidChangeWorkspaceFoldersParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, Hover as LspHover,
    HoverContents, HoverParams, InitializeParams, InitializeResult, Location, MarkupContent,
    MarkupKind, NumberOrString, PublishDiagnosticsParams, ServerInfo, Uri,
};
use seal_ide::{
    AnalysisHost, Cancellable, CancellationToken, Cancelled, Diagnostic, DocumentSymbol, Hover,
    NavigationTarget,
};
use seal_lsp_rpc::scheduler::{self, Lane, Task, TaskPool};
use seal_lsp_rpc::{
    FrameError, FrameReader, FrameWriter, Incoming, Outgoing, RequestId, RpcError, error_codes,
};
use seal_vfs::{FileId, PositionEncoding, Vfs, VfsChange, VfsPath};
use seal_workspace::{RootState, Workspace};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

use crate::args::Args;
use crate::capabilities::{negotiate, server_capabilities};
use crate::convert;
use crate::logging::Logger;
use crate::project;
use crate::sync;

/// How long a document may go without edits before syntax diagnostics run.
const DIAGNOSTIC_DEBOUNCE: Duration = Duration::from_millis(250);
/// The budget of one diagnostics pass.
const DIAGNOSTIC_DEADLINE: Duration = Duration::from_secs(30);
/// The budget of one document-symbols request.
const SYMBOL_DEADLINE: Duration = Duration::from_millis(300);
/// The budget of one navigation or hover request.
const NAVIGATION_DEADLINE: Duration = Duration::from_millis(300);

/// A message for the main loop.
pub(crate) enum Event {
    /// A message from the client.
    Incoming(Incoming),
    /// A task finished.
    TaskFinished(TaskOutcome),
    /// The client closed the stream.
    ReaderClosed,
}

/// The navigation request a task serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavigationFeature {
    Definition,
    Declaration,
    TypeDefinition,
}

/// The result of one pool task.
pub(crate) enum TaskOutcome {
    /// Document symbols for a request.
    Symbols {
        /// The request being answered.
        id: RequestId,
        /// The file the symbols describe.
        file: FileId,
        /// The snapshot's VFS, used to convert offsets.
        vfs: Arc<Vfs>,
        /// The feature result.
        result: Cancellable<Vec<DocumentSymbol>>,
        /// The revision the task started from.
        revision: u64,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// A definition-like request for one position.
    Navigation {
        /// The request being answered.
        id: RequestId,
        /// Which navigation feature the request asked for.
        feature: NavigationFeature,
        /// The file the request names.
        file: FileId,
        /// The byte offset the request names.
        offset: u32,
        /// The feature result.
        result: Cancellable<Option<NavigationTarget>>,
        /// The revision the task started from.
        revision: u64,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// A hover request for one position.
    Hover {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The byte offset the request names.
        offset: u32,
        /// The feature result.
        result: Cancellable<Option<Hover>>,
        /// The revision the task started from.
        revision: u64,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// Diagnostics for a document version.
    Diagnostics {
        /// The document.
        file: FileId,
        /// The version the diagnostics describe.
        version: i32,
        /// The feature result.
        result: Cancellable<Vec<Diagnostic>>,
    },
    /// A task panicked.
    Panicked {
        /// The request that died, when the task served one.
        id: Option<RequestId>,
    },
}

/// The protocol lifecycle of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifecycle {
    Uninitialized,
    Running,
    ShuttingDown,
}

struct InFlight {
    token: CancellationToken,
}

struct PendingDiagnostics {
    due: Instant,
    version: i32,
}

struct Server {
    lifecycle: Lifecycle,
    encoding: PositionEncoding,
    host: AnalysisHost,
    pool: TaskPool,
    events: Sender<Event>,
    outgoing: SyncSender<Outgoing>,
    logger: Logger,
    in_flight: HashMap<RequestId, InFlight>,
    pending_diagnostics: BTreeMap<FileId, PendingDiagnostics>,
    running_diagnostics: HashSet<FileId>,
    shutdown_received: bool,
    exit_requested: bool,
    started: Instant,
}

/// Runs the server until `exit` or end of input.
pub(crate) fn run(args: Args, logger: Logger) -> ExitCode {
    let (event_sender, event_receiver) = mpsc::channel();
    // The outbox is bounded: a client that stops reading blocks the writer and
    // then the main loop, which is the correct backpressure for a protocol
    // stream where responses must never be dropped.
    let (outgoing_sender, outgoing_receiver) = mpsc::sync_channel(1024);
    let writer = spawn_writer(outgoing_receiver, logger.clone());
    spawn_reader(event_sender.clone(), logger.clone());

    let threads = args.threads.unwrap_or_else(scheduler::default_threads);
    logger.info(format!(
        "seal-lsp {} starting with {threads} worker(s)",
        env!("CARGO_PKG_VERSION")
    ));

    let mut server = Server::new(event_sender, outgoing_sender, logger.clone(), threads);
    let code = server.main_loop(event_receiver);
    logger.info("seal-lsp stopped");
    drop(server);
    let _ = writer.join();
    code
}

fn spawn_reader(sender: Sender<Event>, logger: Logger) {
    let thread_logger = logger.clone();
    let spawned = thread::Builder::new()
        .name("seal-lsp-reader".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            let mut reader = FrameReader::new(io::BufReader::new(stdin.lock()));
            loop {
                match reader.read() {
                    Ok(Some(message)) => {
                        if sender.send(Event::Incoming(message)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        report_frame_error(&thread_logger, &error);
                        break;
                    }
                }
            }
            let _ = sender.send(Event::ReaderClosed);
        });
    if let Err(error) = spawned {
        logger.error(format!("could not start the reader thread: {error}"));
    }
}

fn report_frame_error(logger: &Logger, error: &FrameError) {
    match error {
        FrameError::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            logger.debug("input ended in the middle of a message");
        }
        _ => logger.error(format!("input framing failed: {error}")),
    }
}

fn spawn_writer(receiver: Receiver<Outgoing>, logger: Logger) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("seal-lsp-writer".to_owned())
        .spawn(move || {
            let stdout = io::stdout();
            let mut writer = FrameWriter::new(io::BufWriter::new(stdout.lock()));
            while let Ok(message) = receiver.recv() {
                if let Err(error) = writer.write(&message) {
                    logger.error(format!("writing to the client failed: {error}"));
                    break;
                }
            }
        })
        .expect("the writer thread starts")
}

impl Server {
    fn new(
        events: Sender<Event>,
        outgoing: SyncSender<Outgoing>,
        logger: Logger,
        threads: usize,
    ) -> Self {
        Self {
            lifecycle: Lifecycle::Uninitialized,
            encoding: PositionEncoding::Utf16,
            host: AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new()),
            pool: TaskPool::new(threads),
            events,
            outgoing,
            logger,
            in_flight: HashMap::new(),
            pending_diagnostics: BTreeMap::new(),
            running_diagnostics: HashSet::new(),
            shutdown_received: false,
            exit_requested: false,
            started: Instant::now(),
        }
    }

    fn main_loop(&mut self, events: Receiver<Event>) -> ExitCode {
        loop {
            if self.exit_requested {
                break;
            }
            match self.next_wakeup() {
                Some(delay) => match events.recv_timeout(delay) {
                    Ok(Event::Incoming(message)) => self.dispatch(message),
                    Ok(Event::TaskFinished(outcome)) => self.finish(outcome),
                    Ok(Event::ReaderClosed) => break,
                    Err(RecvTimeoutError::Timeout) => self.schedule_due_diagnostics(),
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match events.recv() {
                    Ok(Event::Incoming(message)) => self.dispatch(message),
                    Ok(Event::TaskFinished(outcome)) => self.finish(outcome),
                    Ok(Event::ReaderClosed) | Err(_) => break,
                },
            }
        }
        self.exit_code()
    }

    fn exit_code(&self) -> ExitCode {
        if self.shutdown_received {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        }
    }

    fn next_wakeup(&self) -> Option<Duration> {
        let now = Instant::now();
        self.pending_diagnostics
            .iter()
            .filter(|(file, _)| !self.running_diagnostics.contains(file))
            .map(|(_, pending)| pending.due.saturating_duration_since(now))
            .min()
    }

    fn dispatch(&mut self, message: Incoming) {
        match message {
            Incoming::Request { id, method, params } => {
                let guarded = panic::catch_unwind(AssertUnwindSafe(|| {
                    self.handle_request(&id, &method, params);
                }));
                if guarded.is_err() {
                    self.in_flight.remove(&id);
                    self.respond_error(&id, error_codes::INTERNAL_ERROR, "internal error");
                }
            }
            Incoming::Notification { method, params } => {
                let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                    self.handle_notification(&method, params);
                }));
            }
            Incoming::Response { .. } => {
                self.logger
                    .debug("ignoring a response; no server-originated request is pending");
            }
            Incoming::Invalid { id, error } => match id {
                Some(id) => self.send(Outgoing::error(id, error)),
                None => self.logger.error(format!("invalid message: {error}")),
            },
        }
    }

    fn handle_request(&mut self, id: &RequestId, method: &str, params: Option<Box<RawValue>>) {
        if method == "initialize" {
            if self.lifecycle != Lifecycle::Uninitialized {
                return self.respond_error(
                    id,
                    error_codes::INVALID_REQUEST,
                    "the server is already initialized",
                );
            }
            return self.initialize(id, params);
        }
        match self.lifecycle {
            Lifecycle::Uninitialized => {
                return self.respond_error(
                    id,
                    error_codes::SERVER_NOT_INITIALIZED,
                    "the server is not initialized",
                );
            }
            Lifecycle::ShuttingDown => {
                return self.respond_error(
                    id,
                    error_codes::INVALID_REQUEST,
                    "the server is shutting down",
                );
            }
            Lifecycle::Running => {}
        }
        match method {
            "shutdown" => {
                self.lifecycle = Lifecycle::ShuttingDown;
                self.shutdown_received = true;
                self.cancel_all();
                self.respond(id.clone(), serde_json::Value::Null);
            }
            "textDocument/documentSymbol" => self.document_symbols(id, params),
            "textDocument/definition" => {
                self.navigation_request(id, params, NavigationFeature::Definition)
            }
            "textDocument/declaration" => {
                self.navigation_request(id, params, NavigationFeature::Declaration)
            }
            "textDocument/typeDefinition" => {
                self.navigation_request(id, params, NavigationFeature::TypeDefinition)
            }
            "textDocument/hover" => self.hover_request(id, params),
            "seal/status" => self.status(id),
            other => self.respond_error(
                id,
                error_codes::METHOD_NOT_FOUND,
                format!("unknown method `{other}`"),
            ),
        }
    }

    fn handle_notification(&mut self, method: &str, params: Option<Box<RawValue>>) {
        if method == "exit" {
            self.exit_requested = true;
            return;
        }
        if self.lifecycle != Lifecycle::Running {
            self.logger
                .debug(format!("ignoring `{method}` outside the running lifecycle"));
            return;
        }
        match method {
            "initialized" => self.logger.debug("client initialized"),
            "$/cancelRequest" => self.cancel_request(params),
            "textDocument/didOpen" => self.did_open(params),
            "textDocument/didChange" => self.did_change(params),
            "textDocument/didClose" => self.did_close(params),
            "textDocument/didSave" => self.did_save(params),
            "workspace/didChangeWorkspaceFolders" => self.change_workspace_folders(params),
            "/setTrace" => {}
            other => self
                .logger
                .debug(format!("ignoring notification `{other}`")),
        }
    }

    #[allow(deprecated)]
    fn initialize(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: InitializeParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send(Outgoing::error(id.clone(), error)),
        };
        self.encoding = negotiate(&params.capabilities);
        let mut workspace = Workspace::new();
        if let Some(folders) = &params.workspace_folders {
            for folder in folders {
                match VfsPath::from_uri(folder.uri.as_str()) {
                    Ok(path) => {
                        workspace.add_root(path);
                    }
                    Err(error) => self.logger.warn(format!(
                        "ignoring workspace folder `{}`: {error}",
                        folder.name
                    )),
                }
            }
        } else if let Some(root) = &params.root_uri {
            match VfsPath::from_uri(root.as_str()) {
                Ok(path) => {
                    workspace.add_root(path);
                }
                Err(error) => self.logger.warn(format!("ignoring root URI: {error}")),
            }
        }
        self.load_project(&workspace);
        self.host.set_workspace(workspace);
        self.lifecycle = Lifecycle::Running;
        let result = InitializeResult {
            capabilities: server_capabilities(self.encoding),
            server_info: Some(ServerInfo {
                name: "seal-lsp".to_owned(),
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            }),
        };
        self.logger.info(format!(
            "initialized with {} encoding and {} root(s)",
            self.encoding.as_str(),
            self.host.workspace().len()
        ));
        self.respond(id.clone(), result);
    }

    fn document_symbols(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: DocumentSymbolParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send(Outgoing::error(id.clone(), error)),
        };
        let path = match VfsPath::from_uri(params.text_document.uri.as_str()) {
            Ok(path) => path,
            Err(error) => {
                return self.respond_error(
                    id,
                    error_codes::REQUEST_FAILED,
                    format!("unsupported document URI: {error}"),
                );
            }
        };
        let Some(file) = self.host.vfs().file_id(&path) else {
            return self.respond_empty_symbols(id);
        };
        if self.host.vfs().text(file).is_none() {
            return self.respond_empty_symbols(id);
        }
        let token = CancellationToken::new().with_deadline(SYMBOL_DEADLINE);
        self.in_flight.insert(
            id.clone(),
            InFlight {
                token: token.clone(),
            },
        );
        self.spawn_symbols(id.clone(), file, token, 0);
    }

    fn spawn_symbols(
        &mut self,
        id: RequestId,
        file: FileId,
        token: CancellationToken,
        attempts: u32,
    ) {
        let snapshot = self.host.snapshot();
        let vfs = Arc::clone(snapshot.vfs());
        let revision = snapshot.revision();
        let events = self.events.clone();
        let task_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                snapshot.document_symbols(file, &token)
            })) {
                Ok(result) => TaskOutcome::Symbols {
                    id: task_id,
                    file,
                    vfs,
                    result,
                    revision,
                    attempts,
                },
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send(Event::TaskFinished(outcome));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_error(
                &response_id,
                error_codes::REQUEST_FAILED,
                "the server is busy; retry the request",
            );
        }
    }

    fn finish(&mut self, outcome: TaskOutcome) {
        match outcome {
            TaskOutcome::Symbols {
                id,
                file,
                vfs,
                result,
                revision,
                attempts,
            } => {
                let entry = self.in_flight.remove(&id);
                match result {
                    Ok(symbols) => self.respond_symbols(id, file, &vfs, symbols),
                    Err(reason @ Cancelled::Stale) => {
                        let retry = self.should_retry(entry.as_ref(), attempts, revision);
                        if retry {
                            let token = CancellationToken::new().with_deadline(SYMBOL_DEADLINE);
                            self.in_flight.insert(
                                id.clone(),
                                InFlight {
                                    token: token.clone(),
                                },
                            );
                            self.spawn_symbols(id, file, token, attempts + 1);
                        } else {
                            self.respond_cancelled(&id, reason);
                        }
                    }
                    Err(Cancelled::Requested) => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                }
            }
            TaskOutcome::Navigation {
                id,
                feature,
                file,
                offset,
                result,
                revision,
                attempts,
            } => {
                let entry = self.in_flight.remove(&id);
                match result {
                    Ok(target) => self.respond_navigation(id, target),
                    Err(reason) => {
                        if self.should_retry(entry.as_ref(), attempts, revision) {
                            let token = CancellationToken::new().with_deadline(NAVIGATION_DEADLINE);
                            self.in_flight.insert(
                                id.clone(),
                                InFlight {
                                    token: token.clone(),
                                },
                            );
                            self.spawn_navigation(id, feature, file, offset, token, attempts + 1);
                        } else {
                            self.respond_cancelled(&id, reason);
                        }
                    }
                }
            }
            TaskOutcome::Hover {
                id,
                file,
                offset,
                result,
                revision,
                attempts,
            } => {
                let entry = self.in_flight.remove(&id);
                match result {
                    Ok(hover) => self.respond_hover(id, file, hover),
                    Err(reason) => {
                        if self.should_retry(entry.as_ref(), attempts, revision) {
                            let token = CancellationToken::new().with_deadline(NAVIGATION_DEADLINE);
                            self.in_flight.insert(
                                id.clone(),
                                InFlight {
                                    token: token.clone(),
                                },
                            );
                            self.spawn_hover(id, file, offset, token, attempts + 1);
                        } else {
                            self.respond_cancelled(&id, reason);
                        }
                    }
                }
            }
            TaskOutcome::Diagnostics {
                file,
                version,
                result,
            } => {
                self.running_diagnostics.remove(&file);
                if let Ok(diagnostics) = result {
                    if self.version_matches(file, version) {
                        self.publish_diagnostics(file, version, &diagnostics);
                    }
                }
                self.maybe_spawn_pending(file);
            }
            TaskOutcome::Panicked { id } => {
                if let Some(id) = id {
                    self.in_flight.remove(&id);
                    self.respond_error(&id, error_codes::INTERNAL_ERROR, "internal error");
                }
            }
        }
    }

    fn respond_symbols(
        &self,
        id: RequestId,
        file: FileId,
        vfs: &Vfs,
        symbols: Vec<DocumentSymbol>,
    ) {
        let Some(index) = vfs.line_index(file) else {
            return self.respond(id, DocumentSymbolResponse::Nested(Vec::new()));
        };
        let converted = symbols
            .iter()
            .map(|symbol| convert::document_symbol(&index, self.encoding, symbol))
            .collect();
        self.respond(id, DocumentSymbolResponse::Nested(converted));
    }

    fn respond_empty_symbols(&self, id: &RequestId) {
        self.respond(id.clone(), DocumentSymbolResponse::Nested(Vec::new()));
    }

    /// Returns whether a stale request should run again on the current revision.
    ///
    /// Only the first attempt retries, only when the client did not cancel it,
    /// and only when the host moved past the revision the task started from.
    fn should_retry(&self, entry: Option<&InFlight>, attempts: u32, revision: u64) -> bool {
        attempts == 0
            && entry.is_some_and(|entry| !entry.token.is_cancelled())
            && self.host.revision() > revision
    }

    fn navigation_request(
        &mut self,
        id: &RequestId,
        params: Option<Box<RawValue>>,
        feature: NavigationFeature,
    ) {
        let params: GotoDefinitionParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send(Outgoing::error(id.clone(), error)),
        };
        let Some((file, offset)) = self.position(&params.text_document_position_params) else {
            return self.respond(id.clone(), serde_json::Value::Null);
        };
        let token = CancellationToken::new().with_deadline(NAVIGATION_DEADLINE);
        self.in_flight.insert(
            id.clone(),
            InFlight {
                token: token.clone(),
            },
        );
        self.spawn_navigation(id.clone(), feature, file, offset, token, 0);
    }

    fn hover_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: HoverParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send(Outgoing::error(id.clone(), error)),
        };
        let Some((file, offset)) = self.position(&params.text_document_position_params) else {
            return self.respond(id.clone(), serde_json::Value::Null);
        };
        let token = CancellationToken::new().with_deadline(NAVIGATION_DEADLINE);
        self.in_flight.insert(
            id.clone(),
            InFlight {
                token: token.clone(),
            },
        );
        self.spawn_hover(id.clone(), file, offset, token, 0);
    }

    /// Maps a protocol position to a file and a byte offset.
    fn position(&self, params: &lsp_types::TextDocumentPositionParams) -> Option<(FileId, u32)> {
        let path = VfsPath::from_uri(params.text_document.uri.as_str()).ok()?;
        let file = self.host.vfs().file_id(&path)?;
        let index = self.host.vfs().line_index(file)?;
        Some((
            file,
            index.offset(
                params.position.line,
                params.position.character,
                self.encoding,
            ),
        ))
    }

    fn spawn_navigation(
        &mut self,
        id: RequestId,
        feature: NavigationFeature,
        file: FileId,
        offset: u32,
        token: CancellationToken,
        attempts: u32,
    ) {
        let snapshot = self.host.snapshot();
        let revision = snapshot.revision();
        let events = self.events.clone();
        let task_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| match feature {
                NavigationFeature::Definition => snapshot.definition(file, offset, &token),
                NavigationFeature::Declaration => snapshot.declaration(file, offset, &token),
                NavigationFeature::TypeDefinition => snapshot.type_definition(file, offset, &token),
            })) {
                Ok(result) => TaskOutcome::Navigation {
                    id: task_id,
                    feature,
                    file,
                    offset,
                    result,
                    revision,
                    attempts,
                },
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send(Event::TaskFinished(outcome));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_error(
                &response_id,
                error_codes::REQUEST_FAILED,
                "the server is busy; retry the request",
            );
        }
    }

    fn spawn_hover(
        &mut self,
        id: RequestId,
        file: FileId,
        offset: u32,
        token: CancellationToken,
        attempts: u32,
    ) {
        let snapshot = self.host.snapshot();
        let revision = snapshot.revision();
        let events = self.events.clone();
        let task_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                snapshot.hover(file, offset, &token)
            })) {
                Ok(result) => TaskOutcome::Hover {
                    id: task_id,
                    file,
                    offset,
                    result,
                    revision,
                    attempts,
                },
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send(Event::TaskFinished(outcome));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_error(
                &response_id,
                error_codes::REQUEST_FAILED,
                "the server is busy; retry the request",
            );
        }
    }

    fn respond_navigation(&self, id: RequestId, target: Option<NavigationTarget>) {
        let location = target.and_then(|target| {
            let path = self.host.vfs().path(target.file)?;
            let uri = uri_of(path)?;
            let index = self.host.vfs().line_index(target.file)?;
            Some(Location::new(
                uri,
                convert::range(&index, target.range, self.encoding),
            ))
        });
        match location {
            Some(location) => self.respond(id, location),
            None => self.respond(id, serde_json::Value::Null),
        }
    }

    fn respond_hover(&self, id: RequestId, file: FileId, hover: Option<Hover>) {
        let response = hover.and_then(|hover| {
            let index = self.host.vfs().line_index(file)?;
            Some(LspHover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: hover.contents,
                }),
                range: Some(convert::range(&index, hover.range, self.encoding)),
            })
        });
        match response {
            Some(hover) => self.respond(id, hover),
            None => self.respond(id, serde_json::Value::Null),
        }
    }

    fn status(&self, id: &RequestId) {
        let roots: Vec<serde_json::Value> = self
            .host
            .workspace()
            .roots()
            .iter()
            .map(|root| {
                serde_json::json!({
                    "path": root.path.as_str(),
                    "state": root_state(&root.state),
                })
            })
            .collect();
        let (project_packages, project_files, primary_package, primary_files) = self
            .host
            .project()
            .map_or((0, 0, String::new(), 0), |project| {
                let primary = project.packages.get(project.primary);
                (
                    project.packages.len(),
                    project
                        .packages
                        .iter()
                        .map(|package| package.files.len())
                        .sum(),
                    primary.map_or_else(String::new, |package| package.name.clone()),
                    primary.map_or(0, |package| package.files.len()),
                )
            });
        let payload = serde_json::json!({
            "server": "seal-lsp",
            "version": env!("CARGO_PKG_VERSION"),
            "encoding": self.encoding.as_str(),
            "revision": self.host.revision(),
            "files": self.host.vfs().file_count(),
            "projectPackages": project_packages,
            "projectFiles": project_files,
            "primaryPackage": primary_package,
            "primaryFiles": primary_files,
            "openDocuments": self.host.vfs().open_document_count(),
            "roots": roots,
            "pendingDiagnostics": self.pending_diagnostics.len(),
            "inFlight": self.in_flight.len(),
            "workers": self.pool.worker_count(),
            "uptimeMs": self.started.elapsed().as_millis() as u64,
        });
        self.respond(id.clone(), payload);
    }

    fn cancel_request(&mut self, params: Option<Box<RawValue>>) {
        let params: CancelParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => {
                self.logger.warn(format!("invalid cancel request: {error}"));
                return;
            }
        };
        let id = match params.id {
            NumberOrString::Number(number) => RequestId::Number(i64::from(number)),
            NumberOrString::String(text) => RequestId::String(text),
        };
        match self.in_flight.get(&id) {
            Some(entry) => {
                entry.token.cancel();
                self.logger.debug(format!("cancelled request {id}"));
            }
            None => self
                .logger
                .debug(format!("cancel for unknown request {id}")),
        }
    }

    fn cancel_all(&mut self) {
        for entry in self.in_flight.values() {
            entry.token.cancel();
        }
    }

    fn did_open(&mut self, params: Option<Box<RawValue>>) {
        let params: DidOpenTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didOpen: {error}")),
        };
        let (path, batch) = match sync::open_batch(&params) {
            Ok(batch) => batch,
            Err(error) => return self.logger.warn(format!("ignoring didOpen: {error}")),
        };
        let change = self.host.vfs().apply(&batch);
        self.host.apply_vfs_change(&change);
        self.schedule_diagnostics(&change);
        self.refresh_project(&path);
        self.logger.debug(format!(
            "opened {path} at version {}",
            params.text_document.version
        ));
    }

    fn did_change(&mut self, params: Option<Box<RawValue>>) {
        let params: DidChangeTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didChange: {error}")),
        };
        let batch = match sync::change_batch(self.host.vfs(), &params, self.encoding) {
            Ok(batch) => batch,
            Err(error) => return self.logger.warn(format!("ignoring didChange: {error}")),
        };
        let change = self.host.vfs().apply(&batch);
        self.host.apply_vfs_change(&change);
        self.schedule_diagnostics(&change);
    }

    fn did_close(&mut self, params: Option<Box<RawValue>>) {
        let params: DidCloseTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didClose: {error}")),
        };
        let (path, batch) = match sync::close_batch(&params) {
            Ok(batch) => batch,
            Err(error) => return self.logger.warn(format!("ignoring didClose: {error}")),
        };
        let change = self.host.vfs().apply(&batch);
        self.host.apply_vfs_change(&change);
        for changed in &change.changed {
            self.pending_diagnostics.remove(&changed.id);
            self.clear_diagnostics(changed.id);
        }
        self.logger.debug(format!("closed {path}"));
    }

    fn did_save(&mut self, params: Option<Box<RawValue>>) {
        let params: DidSaveTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didSave: {error}")),
        };
        if self.logger.enabled(crate::logging::Level::Debug) {
            self.logger
                .debug(format!("saved {}", params.text_document.uri.as_str()));
        }
        match VfsPath::from_uri(params.text_document.uri.as_str()) {
            Ok(path) => self.refresh_project(&path),
            Err(error) => self
                .logger
                .warn(format!("ignoring saved document URI: {error}")),
        }
    }

    fn change_workspace_folders(&mut self, params: Option<Box<RawValue>>) {
        let params: DidChangeWorkspaceFoldersParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => {
                return self
                    .logger
                    .warn(format!("invalid didChangeWorkspaceFolders: {error}"));
            }
        };
        let mut workspace = self.host.workspace().clone();
        for folder in &params.event.removed {
            let Ok(path) = VfsPath::from_uri(folder.uri.as_str()) else {
                continue;
            };
            let id = workspace
                .root_for_path(&path)
                .filter(|root| root.path == path)
                .map(|root| root.id);
            if let Some(id) = id {
                workspace.remove_root(id);
            }
        }
        for folder in &params.event.added {
            match VfsPath::from_uri(folder.uri.as_str()) {
                Ok(path) => {
                    workspace.add_root(path);
                }
                Err(error) => self.logger.warn(format!(
                    "ignoring workspace folder `{}`: {error}",
                    folder.name
                )),
            }
        }
        self.load_project(&workspace);
        self.host.set_workspace(workspace);
    }

    /// Loads the project model from the workspace roots.
    ///
    /// Discovery decides the packages, their files, dependencies, and prelude;
    /// this reads every described file into the VFS and installs the model. An
    /// open document's overlay still wins for analysis; the VFS resolves it
    /// before the disk text.
    fn load_project(&mut self, workspace: &Workspace) {
        match project::install(&mut self.host, workspace) {
            Ok(installed) => {
                for warning in &installed.warnings {
                    self.logger.warn(warning.clone());
                }
                self.logger.info(format!(
                    "installed {} package(s) with {} source file(s) from {} root(s)",
                    installed.packages,
                    installed.files,
                    workspace.len()
                ));
            }
            Err(error) => self.logger.warn(format!("project model rejected: {error}")),
        }
    }

    /// Reloads the project when `path` is a source the model does not know yet.
    ///
    /// A file created during the session is absent from the model until it is
    /// saved, so a save is what brings it in. Opening a file that already lives
    /// on disk but was created after initialization also refreshes the model.
    fn refresh_project(&mut self, path: &VfsPath) {
        if !self.host.workspace().contains(path) {
            return;
        }
        let Some(file) = self.host.vfs().file_id(path) else {
            return;
        };
        if self
            .host
            .project()
            .is_some_and(|project| project.package_of_file(file).is_some())
        {
            return;
        }
        let workspace = self.host.workspace().clone();
        self.load_project(&workspace);
    }

    fn schedule_diagnostics(&mut self, change: &VfsChange) {
        let now = Instant::now();
        for changed in &change.changed {
            if !changed.text_changed {
                continue;
            }
            match &changed.text {
                Some(_) => {
                    let version = self.host.vfs().overlay_version(changed.id).unwrap_or(0);
                    self.pending_diagnostics.insert(
                        changed.id,
                        PendingDiagnostics {
                            due: now + DIAGNOSTIC_DEBOUNCE,
                            version,
                        },
                    );
                }
                None => {
                    self.pending_diagnostics.remove(&changed.id);
                    self.clear_diagnostics(changed.id);
                }
            }
        }
    }

    fn schedule_due_diagnostics(&mut self) {
        let now = Instant::now();
        let due: Vec<FileId> = self
            .pending_diagnostics
            .iter()
            .filter(|(file, pending)| {
                pending.due <= now && !self.running_diagnostics.contains(file)
            })
            .map(|(file, _)| *file)
            .collect();
        for file in due {
            let Some(pending) = self.pending_diagnostics.remove(&file) else {
                continue;
            };
            self.spawn_diagnostics(file, pending.version);
        }
    }

    fn maybe_spawn_pending(&mut self, file: FileId) {
        if self.running_diagnostics.contains(&file) {
            return;
        }
        let due = match self.pending_diagnostics.get(&file) {
            Some(pending) => pending.due,
            None => return,
        };
        if due > Instant::now() {
            return;
        }
        if let Some(pending) = self.pending_diagnostics.remove(&file) {
            self.spawn_diagnostics(file, pending.version);
        }
    }

    fn spawn_diagnostics(&mut self, file: FileId, version: i32) {
        let snapshot = self.host.snapshot();
        let token = CancellationToken::new().with_deadline(DIAGNOSTIC_DEADLINE);
        let events = self.events.clone();
        self.running_diagnostics.insert(file);
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                snapshot.syntax_diagnostics(file, &token)
            })) {
                Ok(result) => TaskOutcome::Diagnostics {
                    file,
                    version,
                    result,
                },
                Err(_) => TaskOutcome::Diagnostics {
                    file,
                    version,
                    result: Err(Cancelled::Requested),
                },
            };
            let _ = events.send(Event::TaskFinished(outcome));
        });
        if !self.pool.spawn(Lane::Background, task) {
            self.running_diagnostics.remove(&file);
            self.pending_diagnostics
                .entry(file)
                .or_insert(PendingDiagnostics {
                    due: Instant::now() + Duration::from_millis(50),
                    version,
                });
        }
    }

    fn version_matches(&self, file: FileId, version: i32) -> bool {
        self.host.vfs().overlay_version(file) == Some(version)
    }

    fn publish_diagnostics(&self, file: FileId, version: i32, diagnostics: &[Diagnostic]) {
        let vfs = self.host.vfs();
        let Some(path) = vfs.path(file) else {
            return;
        };
        let Some(uri) = uri_of(path) else {
            return;
        };
        let Some(index) = vfs.line_index(file) else {
            return;
        };
        let diagnostics = diagnostics
            .iter()
            .map(|diagnostic| convert::diagnostic(&index, self.encoding, diagnostic))
            .collect();
        self.notify(
            "textDocument/publishDiagnostics",
            PublishDiagnosticsParams {
                uri,
                diagnostics,
                version: Some(version),
            },
        );
    }

    fn clear_diagnostics(&self, file: FileId) {
        let Some(path) = self.host.vfs().path(file) else {
            return;
        };
        let Some(uri) = uri_of(path) else {
            return;
        };
        self.notify(
            "textDocument/publishDiagnostics",
            PublishDiagnosticsParams {
                uri,
                diagnostics: Vec::new(),
                version: None,
            },
        );
    }

    fn respond_cancelled(&self, id: &RequestId, reason: Cancelled) {
        let (code, message) = match reason {
            Cancelled::Requested => (error_codes::REQUEST_CANCELLED, "request cancelled"),
            Cancelled::Stale => (
                error_codes::CONTENT_MODIFIED,
                "the document changed while the request ran",
            ),
        };
        self.respond_error(id, code, message);
    }

    fn respond(&self, id: RequestId, value: impl Serialize) {
        match Outgoing::result(id.clone(), value) {
            Ok(message) => self.send(message),
            Err(error) => {
                self.logger
                    .error(format!("could not encode a response: {error}"));
                self.respond_error(&id, error_codes::INTERNAL_ERROR, "internal error");
            }
        }
    }

    fn respond_error(&self, id: &RequestId, code: i32, message: impl Into<String>) {
        self.send(Outgoing::error(id.clone(), RpcError::new(code, message)));
    }

    fn notify(&self, method: &str, params: impl Serialize) {
        match Outgoing::notification(method, params) {
            Ok(message) => self.send(message),
            Err(error) => self
                .logger
                .error(format!("could not encode `{method}`: {error}")),
        }
    }

    fn send(&self, message: Outgoing) {
        if self.outgoing.send(message).is_err() {
            self.logger.debug("the client channel is closed");
        }
    }
}

fn uri_of(path: &VfsPath) -> Option<Uri> {
    let uri = path.to_uri()?;
    Uri::from_str(&uri).ok()
}

fn root_state(state: &RootState) -> &'static str {
    match state {
        RootState::Loading => "loading",
        RootState::Ready => "ready",
        RootState::Degraded { .. } => "degraded",
        RootState::Failed { .. } => "failed",
    }
}

fn parse_params<T: DeserializeOwned>(params: Option<Box<RawValue>>) -> Result<T, RpcError> {
    let raw = params.as_ref().map(|value| value.get()).unwrap_or("null");
    serde_json::from_str(raw).map_err(|error| {
        RpcError::new(
            error_codes::INVALID_PARAMS,
            format!("invalid params: {error}"),
        )
    })
}
