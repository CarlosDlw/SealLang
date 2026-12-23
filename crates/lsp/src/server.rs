//! The server: one main loop, one reader, one writer, and an analysis pool.
//!
//! The main loop is the only thread that mutates the virtual file system and
//! the analysis host. It applies document changes immediately, schedules
//! expensive work on the pool, routes results back, and never blocks on a
//! worker. Every request is answered exactly once, including a cancelled one.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::process::{ExitCode, ExitStatus};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use lsp_types::Diagnostic as LspDiagnostic;
use lsp_types::{
    CancelParams, CodeAction, CodeActionParams, CodeLens, CodeLensParams,
    CompletionItem as LspCompletionItem, CompletionList, CompletionParams,
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWorkspaceFoldersParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentDiagnosticParams, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, DocumentSymbolParams, DocumentSymbolResponse, FileChangeType,
    FoldingRangeParams, FullDocumentDiagnosticReport, GotoDefinitionParams, Hover as LspHover,
    HoverContents, HoverParams, InitializeParams, InitializeResult, InlayHint as LspInlayHint,
    InlayHintParams, Location, MarkupContent, MarkupKind, MessageType, NumberOrString,
    PublishDiagnosticsParams, Range as LspRange, RelatedFullDocumentDiagnosticReport,
    RelatedUnchangedDocumentDiagnosticReport, SelectionRangeParams, SemanticTokensDeltaParams,
    SemanticTokensParams, ServerInfo, ShowMessageParams, SignatureHelpParams,
    UnchangedDocumentDiagnosticReport, Uri,
};
use seal_ide::{
    AnalysisHost, AnalysisStamp, Cancellable, CancellationToken, Cancelled, CompletionOptions,
    CompletionTarget, Diagnostic, InlayHints, SnapshotHandle,
};
use seal_lsp_rpc::outgoing::{OutgoingQueue, OutgoingSender, OutgoingStats};
use seal_lsp_rpc::queue::RecvTimeoutError;
use seal_lsp_rpc::scheduler::{self, Lane, Task, TaskPool};
use seal_lsp_rpc::{Incoming, RequestId, RpcError, error_codes};
use seal_metrics::{Counter, Gauge, Histogram, Stage, Timer, TraceScope, increment};
use seal_vfs::{
    Change, ChangeBatch, FileId, FileState, LineIndex, PositionEncoding, TextRange, Vfs, VfsChange,
    VfsPath,
};
use seal_workspace::{RootState, Workspace};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

use crate::args::Args;
use crate::capabilities::{self, negotiate, server_capabilities};
use crate::checker;
use crate::checker_supervisor::{CheckRequest, CheckerSupervisor};
use crate::completion::{self as completion_protocol, CompletionClient, PreparedCompletion};
use crate::config::{CheckMode, Config, InlayHintsConfig};
use crate::convert;
use crate::diagnostics as diagnostics_protocol;
use crate::document_state::{DocumentState, DocumentTable};
use crate::expansion as expansion_protocol;
use crate::freshness::{
    DocumentStamp, FreshnessGate, FreshnessStamp, GateDecision, pull_result_id, token_result_id,
};
use crate::limits::SyncLimits;
use crate::loader::Loader;
use crate::logging::Logger;
use crate::prepared::{
    PreparedMessage, PreparedOutcome, SerializationWorker, WorkerFreshness, enqueue_prepared,
    static_raw,
};
use crate::project;
use crate::semantic;
use crate::sync;
use crate::transport::{
    self, EventMailbox, EventReceiver, EventSender, TransportLimits, join_bounded,
};

/// How long a document may go without edits before syntax diagnostics run.
const DIAGNOSTIC_DEBOUNCE: Duration = Duration::from_millis(250);
/// The reschedulable budget of one background diagnostics pass.
const DIAGNOSTIC_DEADLINE: Duration = Duration::from_secs(2);
/// How many diagnostics tasks may run at once during the initial sweep.
const MAX_DIAGNOSTIC_TASKS: usize = 4;

/// Maximum number of non-base analysis views kept materialized at once.
///
/// The base view always stays loaded. Each target view holds its own package
/// header snapshot, so an unbounded set of open test files would multiply the
/// workspace analysis by the number of targets. Evicting the least recently
/// used idle target view bounds that memory; the next request rematerializes
/// it from the current VFS snapshot.
const MAX_LOADED_TARGET_VIEWS: usize = 1;
/// The soft budget of one document-symbols request.
const SYMBOL_DEADLINE: Duration = Duration::from_millis(500);
/// The soft budget of one navigation request.
const NAVIGATION_DEADLINE: Duration = Duration::from_secs(1);
/// The soft budget of one hover request.
const HOVER_DEADLINE: Duration = Duration::from_millis(500);
/// The soft budget of one signature-help request.
const SIGNATURE_HELP_DEADLINE: Duration = Duration::from_millis(500);
/// The budget of the one retry a deadline-hit signature request gets.
///
/// The first attempt stops when the deadline covers a cold semantic snapshot;
/// one longer retry warms the cache and answers instead of a spurious null.
const SIGNATURE_HELP_COLD_DEADLINE: Duration = Duration::from_millis(1500);
/// One completion attempt: its position, options, and budget.
struct CompletionAttempt {
    /// The file the request names.
    file: FileId,
    /// The byte offset the request names.
    offset: u32,
    /// The presentation and source options.
    options: CompletionOptions,
    /// The cancellation handle, with its deadline.
    token: CancellationToken,
    /// How many attempts the request has had.
    attempts: u32,
    /// When the first attempt started, for the status duration.
    started: Instant,
}

/// Runs a feature's worker-side freshness gate and serializes its answer.
fn prepare_outcome<T>(
    result: Cancellable<T>,
    freshness: &WorkerFreshness,
    token: &CancellationToken,
    prepare: impl FnOnce(T) -> Result<PreparedMessage, serde_json::Error>,
) -> PreparedOutcome {
    if let Err(outcome) = freshness.check(token) {
        return outcome;
    }
    match result {
        Ok(value) => match token.guard(|| prepare(value)) {
            Err(reason) => PreparedOutcome::Cancelled(reason),
            Ok(Ok(message)) => match freshness.check(token) {
                Ok(()) => PreparedOutcome::ready(message),
                Err(outcome) => outcome,
            },
            Ok(Err(error)) => PreparedOutcome::failed(error),
        },
        Err(reason) => PreparedOutcome::Cancelled(reason),
    }
}

/// Returns the current binary revision of a file for an outcome check.
/// The soft budget of one completion request.
const COMPLETION_DEADLINE: Duration = Duration::from_secs(1);
/// The budget of the one retry a deadline-hit completion gets.
///
/// The first attempt stops early when the analysis it needs was never built,
/// and a cancelled query leaves nothing behind: only a longer second attempt
/// can warm it. One retry keeps a slow package from costing every keystroke.
const COMPLETION_COLD_DEADLINE: Duration = Duration::from_millis(1500);
/// The soft budget of one completion resolve request.
const COMPLETION_RESOLVE_DEADLINE: Duration = Duration::from_millis(100);
/// The budget of the one retry a deadline-hit completion resolve gets.
///
/// Resolve reads only the declaration file, but a cold database or a busy
/// machine can outlive the first budget. One longer retry avoids a spurious
/// cancellation error for a request the editor waits on before showing docs.
const COMPLETION_RESOLVE_COLD_DEADLINE: Duration = Duration::from_millis(1500);
/// The soft budget of one inlay-hint request.
const INLAY_HINT_DEADLINE: Duration = Duration::from_secs(1);
/// How long a stale or incomplete hint result waits before the client is asked
/// to request hints again.
const INLAY_REFRESH_DELAY: Duration = Duration::from_millis(150);
/// The soft budget of one full semantic-tokens request.
const TOKEN_DEADLINE: Duration = Duration::from_secs(1);
/// The soft budget of one semantic-token delta request.
const TOKEN_DELTA_DEADLINE: Duration = Duration::from_secs(1);
/// The soft budget of one expansion-lens request.
const EXPANSION_LENS_DEADLINE: Duration = Duration::from_millis(500);
/// The soft budget of one expansion-document request.
const EXPANSION_DOCUMENT_DEADLINE: Duration = Duration::from_secs(2);
/// The soft budget of one folding-range request.
const FOLDING_DEADLINE: Duration = Duration::from_millis(500);
/// The soft budget of one selection-range request.
const SELECTION_DEADLINE: Duration = Duration::from_millis(500);
/// The soft budget of a code-action request.
const CODE_ACTION_DEADLINE: Duration = Duration::from_secs(2);
/// The soft budget of a pull-diagnostics request.
const PULL_DIAGNOSTIC_DEADLINE: Duration = Duration::from_secs(5);
/// The soft budget of a pull-diagnostics request that must materialize a cold
/// target view. Building the view analyzes the full package header closure, so
/// a cold request gets a longer budget than a warm one.
const PULL_DIAGNOSTIC_COLD_DEADLINE: Duration = Duration::from_secs(20);

/// Applies the test-only deadline scale read from the server environment.
///
/// `SEAL_LSP_TEST_DEADLINE_SCALE` lets the E2E harness give every feature a
/// generous budget under parallel CPU load without changing any production
/// budget or any explicit test override; production leaves it unset.
fn feature_deadline(base: Duration) -> Duration {
    static SCALE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let scale = *SCALE.get_or_init(|| {
        std::env::var("SEAL_LSP_TEST_DEADLINE_SCALE")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|scale| *scale > 0)
            .unwrap_or(1)
    });
    base.saturating_mul(u32::try_from(scale).unwrap_or(u32::MAX))
}

/// A message for the main loop.
pub(crate) enum Event {
    /// A message from the client.
    Incoming(Incoming),
    /// A task finished.
    TaskFinished(Box<TaskOutcome>),
    /// The checker child started.
    CheckerStarted {
        /// The checker generation.
        generation: u64,
        /// The workspace root.
        root: VfsPath,
    },
    /// The checker child finished, timed out, or was cancelled.
    CheckerFinished {
        /// The checker generation.
        generation: u64,
        /// The workspace root.
        root: VfsPath,
        /// The package index.
        package: usize,
        /// The exit status, when known.
        status: Option<ExitStatus>,
        /// The accepted output lines.
        lines: Vec<String>,
        /// Whether output exceeded a cap.
        truncated: bool,
        /// The bounded standard error text.
        stderr: String,
        /// Whether the run exceeded its configured timeout.
        timed_out: bool,
        /// When the child started.
        started: Instant,
    },
    /// The checker could not be resolved, spawned, or waited for.
    CheckerFailed {
        /// The checker generation.
        generation: u64,
        /// The workspace root.
        root: VfsPath,
        /// The user-facing failure.
        error: String,
    },
    /// A document synchronization notification was dropped under pressure.
    DroppedSync {
        /// The URI extracted without retaining the document body, if valid.
        uri: Option<String>,
    },
    /// The writer or reader failed and the connection cannot continue.
    TransportFailure {
        /// The logged reason.
        reason: String,
    },
    /// The outgoing budget overflowed; close after the bounded grace period.
    OutgoingOverflow {
        /// The logged reason.
        reason: String,
    },
    /// The client closed the stream.
    ReaderClosed,
    /// A workspace load finished on the loader actor.
    ProjectLoaded {
        /// The load generation that produced this result.
        generation: u64,
        /// The prepared load or the discovery failure.
        result: Result<project::Prepared, String>,
    },
    /// A watched-file read batch finished on the loader actor.
    WatchedFilesRead {
        /// The watched notification identifier.
        batch_id: u64,
        /// The disk states that were read.
        batch: ChangeBatch,
    },
    /// One saved document disk read finished on the loader actor.
    SaveRead {
        /// The saved file path.
        path: VfsPath,
        /// The disk state, or `None` when the file is absent or unreadable.
        state: Option<FileState>,
    },
}

impl Event {
    /// Estimates the accounted bytes of this event for queue limits.
    pub(crate) fn accounted_bytes(&self) -> usize {
        match self {
            Self::Incoming(message) => message.accounted_bytes(),
            Self::TaskFinished(outcome) => outcome.accounted_bytes(),
            Self::CheckerStarted { root, .. } | Self::CheckerFailed { root, .. } => {
                128 + root.as_str().len()
            }
            Self::CheckerFinished {
                root,
                lines,
                stderr,
                ..
            } => {
                160 + root.as_str().len()
                    + lines.iter().map(String::len).sum::<usize>()
                    + stderr.len()
            }
            Self::DroppedSync { uri } => 64 + uri.as_ref().map_or(0, String::len),
            Self::TransportFailure { reason } | Self::OutgoingOverflow { reason } => {
                64 + reason.len()
            }
            Self::ReaderClosed => 32,
            Self::ProjectLoaded { result, .. } => match result {
                Ok(_) => 256,
                Err(error) => 64 + error.len(),
            },
            Self::WatchedFilesRead { batch, .. } => 64 + batch.len() * 64,
            Self::SaveRead { path, .. } => 64 + path.as_str().len(),
        }
    }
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
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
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
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// Quick fixes for a request range.
    CodeActions {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The byte range the request names.
        request: seal_vfs::TextRange,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// A pull diagnostics report.
    PullDiagnostics {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The document version the report describes.
        version: Option<i32>,
        /// The result id the client already has.
        previous: Option<String>,
        /// The serialized report or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// Semantic tokens for a file.
    Tokens {
        /// The request being answered.
        id: RequestId,
        /// The file the tokens describe.
        file: FileId,
        /// The serialized tokens or cancellation.
        outcome: PreparedOutcome,
        /// The packed array computed for the cache, when the file had text.
        cache: Option<semantic::PackedTokens>,
        /// Whether the file has no text and its cached array must be dropped.
        remove_cache: bool,
        /// The array the client holds, when this answers a delta request.
        previous: Option<semantic::PackedTokens>,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request arrived, for the status duration.
        started: Instant,
    },
    /// Folding ranges for a file.
    Folding {
        /// The request being answered.
        id: RequestId,
        /// The file the ranges describe.
        file: FileId,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request arrived, for the status duration.
        started: Instant,
    },
    /// The expansion call sites of a file, for its code lenses.
    ExpansionTargets {
        /// The request being answered.
        id: RequestId,
        /// The file whose calls are described.
        file: FileId,
        /// The serialized lens response or cancellation.
        outcome: PreparedOutcome,
        /// Generated documents the lenses address, recorded on acceptance.
        generated: Vec<(String, GeneratedDocument)>,
        /// The view that produced the generated documents.
        view: usize,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
    },
    /// One generated document's text, prepared on a worker.
    ExpansionDocument {
        /// The request being answered.
        id: RequestId,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
    },
    /// Selection chains for a set of offsets.
    Selection {
        /// The request being answered.
        id: RequestId,
        /// The file the chains describe.
        file: FileId,
        /// The offsets, one per requested position.
        offsets: Vec<u32>,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request arrived, for the status duration.
        started: Instant,
    },
    /// Inlay hints for one file revision.
    InlayHints {
        /// The file the hints describe.
        file: FileId,
        /// The feature result.
        result: Cancellable<Option<Arc<InlayHints>>>,
        /// Prepared answers and hint counts for each waiter captured at spawn time.
        replies: Vec<(RequestId, PreparedOutcome, u64)>,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many stale or deadline retries the request already spent.
        retries: u32,
        /// Whether the incomplete retry was already spent.
        incomplete_retried: bool,
        /// When the request arrived, for the status duration.
        started: Instant,
    },
    /// One prepared inlay-hint answer for a waiter that joined late.
    InlayReply {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The request range used for filtering.
        range: LspRange,
        /// Cached hints used for conversion.
        hints: Arc<InlayHints>,
        /// Configuration snapshot captured at grouping.
        config: InlayHintsConfig,
        /// The waiter cancellation token.
        token: CancellationToken,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// Number of converted hints.
        hints_count: u64,
        /// How many freshness retries this reply already spent.
        attempts: u32,
    },
    /// An inlay-hint task panicked.
    InlayPanicked {
        /// The file whose waiters lose their answer.
        file: FileId,
    },
    /// A completion request for one position.
    Completion {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The byte offset the request names.
        offset: u32,
        /// The cache key the task computed against.
        key: completion_protocol::CompletionKey,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// Whether the analysis returned a completion result.
        present: bool,
        /// Number of items after conversion.
        items: usize,
        /// Number of items with an auto-import edit.
        auto_imports: usize,
        /// Whether the list is incomplete.
        is_incomplete: bool,
        /// Prepared body for the cache, when the result is complete.
        cache: Option<Arc<completion_protocol::PreparedCompletion>>,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request started, for the status duration.
        started: Instant,
    },
    /// A completion resolve request for one item.
    CompletionResolve {
        /// The request being answered.
        id: RequestId,
        /// The declaration file the target names.
        file: FileId,
        /// The item the client sent back.
        item: Box<LspCompletionItem>,
        /// The declaration the item names.
        target: CompletionTarget,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// Whether the declaration carried documentation.
        resolved: bool,
        /// The stamped state the task started from.
        stamp: FreshnessStamp,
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
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// Whether rendering shortened the hover.
        truncated: bool,
        /// Number of hover action links rendered.
        actions: usize,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request started, for the status duration.
        started: Instant,
    },
    /// A signature-help request for one position.
    SignatureHelp {
        /// The request being answered.
        id: RequestId,
        /// The file the request names.
        file: FileId,
        /// The byte offset the request names.
        offset: u32,
        /// The serialized response or cancellation.
        outcome: PreparedOutcome,
        /// Whether the analysis returned a signature-help value.
        present: bool,
        /// Number of signatures kept after caps.
        signatures: usize,
        /// The signature the client had selected before a retrigger.
        previous: Option<String>,
        /// The revision the task started from.
        stamp: FreshnessStamp,
        /// How many attempts the request has had.
        attempts: u32,
        /// When the request started, for the status duration.
        started: Instant,
    },
    /// Diagnostics for a document version.
    Diagnostics {
        /// The document.
        file: FileId,
        /// The version the diagnostics describe; `None` for a closed file.
        version: Option<i32>,
        /// The analysis revision the task started from.
        stamp: FreshnessStamp,
        /// The delivery generation the task belongs to.
        generation: u64,
        /// The header diagnostics of the file, when the task computed them.
        header: Option<Vec<Diagnostic>>,
        /// The number of body diagnostics, when the full aggregate ran.
        body: Option<usize>,
        /// Whether the request asked for the full aggregate.
        full: bool,
        /// The bounded, converted diagnostics or a cancellation.
        result: Cancellable<Vec<LspDiagnostic>>,
        /// Digest of the converted list, computed on the worker.
        digest: u64,
    },
    /// The header diagnostics of one view's project files.
    HeaderPass {
        /// The analysis state the task started from.
        stamp: AnalysisStamp,
        /// The delivery generation the task belongs to.
        generation: u64,
        /// The view whose files the task checked.
        view: usize,
        /// The feature result.
        result: Cancellable<Vec<(FileId, Vec<Diagnostic>)>>,
    },
    /// The parsed and converted result of one checker run.
    CheckerParsed {
        /// The delivery generation the check belonged to.
        generation: u64,
        /// When the checker run started.
        started: Instant,
        /// The converted lists, warnings, and summary metadata.
        result: CheckerParsedOutcome,
    },
    /// One background union/publish computation.
    Publish {
        /// The file whose union was computed.
        file: FileId,
        /// The per-file publish generation this task belongs to.
        generation: u64,
        /// The computed union and optional prepared notification.
        result: Result<PublishOutcome, String>,
    },
    /// A task panicked.
    Panicked {
        /// The request that died, when the task served one.
        id: Option<RequestId>,
    },
}

/// The result of parsing and converting one checker run on a worker.
pub(crate) struct CheckerParsedOutcome {
    /// Converted diagnostics keyed by file.
    lists: BTreeMap<FileId, Vec<LspDiagnostic>>,
    /// How many diagnostics were truncated while converting.
    truncated_diagnostics: usize,
    /// Parser warnings.
    warnings: Vec<String>,
    /// Whether the raw output hit its line or byte cap.
    output_truncated: bool,
    /// Exit status of the checker process.
    status: Option<ExitStatus>,
    /// Stderr summary.
    stderr: String,
    /// Whether the checker timed out.
    timed_out: bool,
}

/// The result of one background diagnostic-union computation.
pub(crate) struct PublishOutcome {
    /// The union diagnostics after dedup and caps.
    diagnostics: Vec<LspDiagnostic>,
    /// Digest of the kept diagnostics.
    digest: u64,
    /// Version attached to the union.
    version: Option<i32>,
    /// Prepared notification, when the client must receive an update.
    message: Option<PreparedMessage>,
    /// Whether the union is empty.
    empty: bool,
}

/// The protocol lifecycle of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifecycle {
    Uninitialized,
    Running,
    ShuttingDown,
}

struct InFlight {
    file: FileId,
    token: CancellationToken,
}

impl InFlight {
    fn new(file: FileId, token: CancellationToken) -> Self {
        Self { file, token }
    }
}

struct PendingDiagnostics {
    due: Instant,
    version: Option<i32>,
    full: bool,
}

/// One client request waiting for a file's current hint analysis.
struct InlayHintWaiter {
    /// The request to answer.
    id: RequestId,
    /// The client range, resolved only when the answer's revision is known.
    range: LspRange,
    /// The client cancellation flag, which never cancels the shared task.
    token: CancellationToken,
}

/// One late inlay-hint request whose answer is serialized by a worker.
struct InlayReplyTask {
    /// The request to answer.
    id: RequestId,
    /// The file the hint analysis belongs to.
    file: FileId,
    /// The client range to convert.
    range: LspRange,
    /// The cached hint analysis for the file revision.
    hints: Arc<InlayHints>,
    /// The captured inlay-hint configuration.
    config: InlayHintsConfig,
    /// The client cancellation flag and deadline.
    token: CancellationToken,
    /// The number of retries already spent.
    attempts: u32,
}

/// One additional request waiting for an identical completion computation.
#[derive(Clone)]
struct CompletionWaiter {
    /// The request to answer.
    id: RequestId,
    /// The request file, retained so a cancelled leader can be replaced.
    file: FileId,
    /// The byte offset the request names.
    offset: u32,
    /// The options the key was built with.
    options: CompletionOptions,
    /// The client cancellation flag.
    token: CancellationToken,
}

/// The in-flight completion task and the requests sharing its result.
struct CompletionGroup {
    /// The request whose worker is running.
    leader: RequestId,
    /// The requests waiting for the leader's complete result.
    followers: Vec<CompletionWaiter>,
}

/// The single analysis task serving every request for one file revision.
struct InlayHintGroup {
    /// The stamped state the task reads.
    stamp: FreshnessStamp,
    /// The shared cancellation flag and deadline of the task.
    token: CancellationToken,
    /// The requests waiting for this task.
    waiters: Vec<InlayHintWaiter>,
    /// The inlay-hint configuration captured when the group started.
    config: InlayHintsConfig,
    /// Cached hints reused by a cache-hit group without analysis.
    preloaded: Option<Arc<InlayHints>>,
    /// When the first request of the group arrived.
    started: Instant,
    /// How many stale or deadline retries the group already spent.
    retries: u32,
    /// Whether the one retry for an incomplete package was spent.
    incomplete_retried: bool,
}

/// A refresh scheduled after a not-ready result.
struct InlayRefresh {
    /// When the refresh becomes due.
    due: Instant,
    /// The revision that must still be current when it is due.
    revision: u64,
}

/// One list the server already sent for a file.
#[derive(Clone)]
struct PublishedList {
    digest: u64,
    version: Option<i32>,
    diagnostics: Arc<Vec<LspDiagnostic>>,
}

/// The marker of one active checker run.
struct CheckerRun;

impl TaskOutcome {
    /// Estimates the accounted bytes of one outcome for internal queue limits.
    pub(crate) fn accounted_bytes(&self) -> usize {
        // Task outcomes are bounded by the pool's finite lanes; this constant
        // covers the enum headers while vector/string contents are accounted
        // by the feature budgets that precede Phase 3.
        512
    }
}

/// The on-save checker state the client renders in its status bar.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckStatus {
    running: bool,
    mode: &'static str,
    files: usize,
    diagnostics: usize,
    last_duration_ms: u64,
    last_error: Option<String>,
}

/// The delivery state of one file.
///
/// The header snapshot is kept even after the frontend list is cleared so a
/// later header change can still be detected for a closed file.
struct PublishedFile {
    uri: Uri,
    frontend: Option<PublishedList>,
    union: Option<PublishedList>,
    header: Vec<Diagnostic>,
}

struct DeferredRequest {
    id: RequestId,
    method: String,
    params: Option<Box<RawValue>>,
}

struct Server {
    lifecycle: Lifecycle,
    encoding: PositionEncoding,
    host: AnalysisHost,
    pool: TaskPool,
    checker_supervisor: CheckerSupervisor,
    loader: Loader,
    load_generation: u64,
    pending_load_generation: Option<u64>,
    load_requests: u64,
    stale_loads: u64,
    loads_installed: u64,
    load_failures: u64,
    last_load_warnings: usize,
    last_load_error: Option<String>,
    reload_waiters: Vec<RequestId>,
    deferred_requests: VecDeque<DeferredRequest>,
    watched_batch_counter: u64,
    pending_check: Option<VfsPath>,
    events: EventSender,
    outgoing: OutgoingSender,
    transport_limits: TransportLimits,
    transport_failed: bool,
    forced_close_due: Option<Instant>,
    actor_failed: bool,
    logger: Logger,
    /// Bounded actor that serializes small control responses and notifications.
    serializer: SerializationWorker,
    /// Shared freshness epoch bumped on every state change.
    freshness_epoch: Arc<AtomicU64>,
    /// Per-file generation of the latest scheduled publish-union computation.
    publish_generations: BTreeMap<FileId, u64>,
    /// Latest global publish generation counter.
    next_publish_generation: u64,
    in_flight: HashMap<RequestId, InFlight>,
    pending_diagnostics: BTreeMap<FileId, PendingDiagnostics>,
    running_diagnostics: HashMap<FileId, u64>,
    published: BTreeMap<FileId, PublishedFile>,
    check_lists: BTreeMap<FileId, Arc<Vec<LspDiagnostic>>>,
    checker: Option<CheckerRun>,
    check_generation: u64,
    /// The epoch of the installed checker diagnostics; bumped whenever the
    /// checker lists change so stamped results cannot mix old and new lists.
    checker_epoch: u64,
    last_check_duration_ms: u64,
    last_check_error: Option<String>,
    sweep: Option<VecDeque<(FileId, bool)>>,
    header_pass_due: Option<Instant>,
    header_pass_running: bool,
    /// The views still waiting for their header pass, with their files.
    header_pass_views: VecDeque<(usize, Vec<FileId>)>,
    /// The view whose header task is in flight.
    header_pass_active: Option<usize>,
    /// How many view databases were released after going idle.
    views_released: u64,
    generation: u64,
    initialized: bool,
    /// Whether the client drives diagnostics through pull requests.
    pull_diagnostics: bool,
    /// Whether the client answers `workspace/diagnostic/refresh`.
    refresh_support: bool,
    /// Whether the client supports `textDocument/inlayHint`.
    inlay_hint_support: bool,
    /// Whether the client answers `workspace/inlayHint/refresh`.
    inlay_refresh_support: bool,
    /// How many inlay-hint requests arrived.
    inlay_hint_requests: u64,
    /// How many hints the last successful request returned.
    inlay_hint_hints: u64,
    /// How long the last inlay-hint request took, in milliseconds.
    last_inlay_hint_ms: u64,
    /// How many inlay-hint requests could not be answered from a complete
    /// analysis.
    inlay_not_ready: u64,
    /// How many inlay-hint requests retried a stale or incomplete revision.
    inlay_stale_retries: u64,
    /// The analysis task and waiters of each file being computed.
    inlay_groups: HashMap<FileId, InlayHintGroup>,
    /// The revision-bound whole-file hint cache.
    inlay_cache: crate::inlay_hints::InlayHintCache,
    /// How many `workspace/inlayHint/refresh` requests were sent.
    inlay_refresh_requests: u64,
    /// The last revision a not-ready result asked the client to refresh.
    inlay_failure_refresh: Option<u64>,
    /// The coalesced refresh waiting for analysis to settle.
    inlay_refresh_due: Option<InlayRefresh>,
    /// Whether the missing refresh capability was already logged.
    inlay_refresh_warned: bool,
    /// The documents currently open in the editor, including files the model
    /// dropped after a disk deletion.
    open_files: BTreeSet<FileId>,
    /// Per-document synchronization state and overlay byte accounting.
    documents: DocumentTable,
    /// The limits enforced at the document boundary.
    sync_limits: SyncLimits,
    /// How many document failure warnings were sent to the client.
    document_warnings: u64,
    /// How many document notifications failed validation or a limit.
    document_failures: u64,
    /// How many incremental changes were ignored while a document was failed.
    ignored_sync_updates: u64,
    /// How many notifications carried a stale version.
    stale_document_versions: u64,
    /// How many successful transitions entered `Desynchronized`.
    desync_transitions: u64,
    /// How many successful transitions entered `RejectedTooLarge`.
    rejected_transitions: u64,
    /// How many full semantic-token requests arrived.
    token_requests: u64,
    /// How long the last semantic-token request took, in milliseconds.
    last_token_ms: u64,
    /// How many semantic-token delta requests arrived.
    token_deltas: u64,
    /// How many folding requests arrived.
    folding_requests: u64,
    /// How long the last folding request took, in milliseconds.
    last_folding_ms: u64,
    /// How many selection requests arrived.
    selection_requests: u64,
    /// How long the last selection request took, in milliseconds.
    last_selection_ms: u64,
    /// The completion capabilities the client advertised.
    completion_client: CompletionClient,
    /// How many completion requests arrived.
    completion_requests: u64,
    /// How many items the last successful completion returned.
    completion_items: u64,
    /// How long the last completion request took, in milliseconds.
    last_completion_ms: u64,
    /// How many completion responses were incomplete.
    completion_incomplete: u64,
    /// How many completion requests joined an identical running build.
    completion_coalesced: u64,
    /// How many completion items were resolved with documentation.
    completion_resolved: u64,
    /// How many offered items carried an auto-import edit.
    completion_auto_imports: u64,
    /// Whether the last completion request exhausted its deadline.
    last_completion_deadline: bool,
    /// The revision- and option-bound completion result cache.
    completion_cache: completion_protocol::CompletionCache,
    /// Identical completion requests that share one running build.
    completion_groups: HashMap<completion_protocol::CompletionKey, CompletionGroup>,
    /// Maps a running leader request to the group it owns.
    completion_leaders: HashMap<RequestId, completion_protocol::CompletionKey>,
    /// The signature-help capabilities the client advertised.
    signature_client: crate::signature::SignatureClient,
    /// Bounded sanitized documentation shared by signature workers.
    signature_docs: Arc<crate::signature::SignatureDocCache>,
    /// How many signature-help requests arrived.
    signature_help_requests: u64,
    /// How many signatures the last successful request returned.
    signature_help_signatures: u64,
    /// How long the last signature-help request took, in milliseconds.
    last_signature_help_ms: u64,
    /// Whether the last signature-help request exhausted its deadline.
    last_signature_help_deadline: bool,
    /// Whether the client accepts Markdown hover content.
    hover_markdown: bool,
    /// How many hover requests arrived.
    hover_requests: u64,
    /// How long the last hover request took, in milliseconds.
    last_hover_ms: u64,
    /// How many rendered hover values were truncated.
    hover_truncations: u64,
    /// Whether the client accepts command links in hover Markdown.
    hover_actions_supported: bool,
    /// How many hover action links were rendered for the client.
    hover_actions_rendered: u64,
    /// Whether the last hover request exhausted its deadline.
    last_hover_deadline: bool,
    /// How many watched-file notifications arrived.
    watched_batches: u64,
    /// How many watched paths were accepted as Seal sources or manifests.
    watched_changes: u64,
    /// How many watched notifications reloaded the model.
    watched_reloads: u64,
    /// The last emitted array per file.
    tokens: HashMap<FileId, semantic::TokenCache>,
    /// Insertion order of `tokens`, for eviction.
    token_order: VecDeque<FileId>,
    /// The array bytes held by `tokens`.
    token_bytes: usize,
    /// The next identifier used for a server-originated request.
    next_server_request: u64,
    config: Config,
    diagnostics_failures: u64,
    body_queries: u64,
    body_diagnostics: u64,
    open_documents_reevaluated: usize,
    last_diagnostic_error: Option<String>,
    shutdown_received: bool,
    exit_requested: bool,
    /// The generated documents this revision handed out, by address.
    ///
    /// A request on a generated document is answered from here, so the main
    /// loop never runs a query to resolve an address. The table belongs to one
    /// revision: an edit can move a call, so the next request clears it.
    generated: HashMap<String, GeneratedDocument>,
    /// The same documents by file, for the response side.
    generated_files: HashMap<FileId, GeneratedDocument>,
    /// The revision the table describes.
    generated_revision: u64,
    /// Whether detailed per-request stage traces are logged.
    metrics_trace: bool,
    /// Test-only delay applied before the first completion attempt.
    ///
    /// Reading `SEAL_LSP_TEST_COMPLETION_DELAY_MS` at startup lets the C7
    /// regression test force a cold deadline deterministically without racing
    /// the scheduler; production runs leave the variable unset.
    test_completion_delay: Option<Duration>,
    /// Test-only override for the completion soft deadline.
    ///
    /// Reading `SEAL_LSP_TEST_COMPLETION_DEADLINE_MS` at startup lets the
    /// cold-deadline tests force the first attempt to expire deterministically
    /// despite scheduling jitter; production leaves it unset.
    test_completion_deadline: Option<Duration>,
    /// Test-only override for the hover soft deadline.
    ///
    /// Reading `SEAL_LSP_TEST_HOVER_DEADLINE_MS` at startup lets a heavy
    /// payload test stay deterministic on a loaded machine; production leaves
    /// it unset.
    test_hover_deadline: Option<Duration>,
    /// Test-only delay applied before the first semantic-token attempt.
    ///
    /// Reading `SEAL_LSP_TEST_SEMANTIC_TOKENS_DELAY_MS` at startup lets the
    /// freshness tests edit the document while a token task holds an older
    /// snapshot; production runs leave the variable unset.
    test_tokens_delay: Option<Duration>,
    started: Instant,
}

/// One generated document a client can address.
///
/// The text and the line index are the ones of the revision that produced the
/// address, so a request on the document needs no query and no snapshot.
#[derive(Clone)]
pub(crate) struct GeneratedDocument {
    /// The generated file the analysis knows.
    file: FileId,
    /// The caller file whose call produced the document.
    producer: FileId,
    /// The displayed name of the document.
    name: String,
    /// The text of the document.
    text: Arc<str>,
    /// The line index of that text.
    index: Arc<LineIndex>,
}

/// The document a request names, resolved.
struct DocumentRef {
    /// The file the analysis knows: a real file or a generated one.
    file: FileId,
    /// The text of the document.
    text: Arc<str>,
    /// The line index of that text.
    index: Arc<LineIndex>,
}

/// How long shutdown waits for the input reader, which may stay blocked on an
/// open client pipe after the exit notification.
const READER_EXIT_WAIT: Duration = Duration::from_millis(250);

/// Runs the server until `exit` or end of input.
pub(crate) fn run(args: Args, logger: Logger) -> ExitCode {
    let limits = TransportLimits::from_env();
    let Some(mailbox) = EventMailbox::new(&limits) else {
        logger.error("could not configure the event mailbox");
        return ExitCode::from(1);
    };
    let event_sender = mailbox.sender();
    let event_receiver = mailbox.receiver();
    let outgoing_queue = OutgoingQueue::new(limits.outgoing);
    let outgoing_sender = outgoing_queue.sender();
    let outgoing_receiver = outgoing_queue.receiver();
    let writer =
        match transport::spawn_writer(outgoing_receiver, event_sender.clone(), logger.clone()) {
            Ok(writer) => writer,
            Err(error) => {
                logger.error(format!("could not start the writer thread: {error}"));
                return ExitCode::from(1);
            }
        };
    let reader = match transport::spawn_reader(
        event_sender.clone(),
        outgoing_sender.clone(),
        logger.clone(),
    ) {
        Ok(reader) => reader,
        Err(error) => {
            logger.error(format!("could not start the reader thread: {error}"));
            outgoing_sender.close();
            let _ = join_bounded(writer, limits.join_timeout);
            return ExitCode::from(1);
        }
    };
    let threads = args.threads.unwrap_or_else(scheduler::default_threads);
    logger.info(format!(
        "seal-lsp {} starting with {threads} worker(s)",
        env!("CARGO_PKG_VERSION")
    ));
    seal_metrics::set_trace_enabled(args.metrics_trace);
    let mut server = match Server::new(
        event_sender,
        outgoing_sender,
        logger.clone(),
        threads,
        args.metrics_trace,
        limits,
    ) {
        Ok(server) => server,
        Err(error) => {
            logger.error(format!("could not start the server actors: {error}"));
            event_receiver.close();
            let _ = join_bounded(writer, limits.join_timeout);
            let _ = join_bounded(reader, limits.join_timeout);
            return ExitCode::from(1);
        }
    };
    let mut code = server.main_loop(&event_receiver);
    event_receiver.close();
    let clean = server.shutdown();
    let writer_joined = join_bounded(writer, limits.join_timeout);
    if !writer_joined {
        logger.error("the writer did not finish before the join deadline");
    }
    if !join_bounded(reader, READER_EXIT_WAIT) {
        logger.debug("the reader is still waiting for input; exiting");
    }
    if !clean || !writer_joined {
        code = ExitCode::from(1);
    }
    logger.info("seal-lsp stopped");
    code
}

impl Server {
    fn new(
        events: EventSender,
        outgoing: OutgoingSender,
        logger: Logger,
        threads: usize,
        metrics_trace: bool,
        transport_limits: TransportLimits,
    ) -> std::io::Result<Self> {
        let test_completion_delay = std::env::var("SEAL_LSP_TEST_COMPLETION_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_completion_deadline = std::env::var("SEAL_LSP_TEST_COMPLETION_DEADLINE_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_hover_deadline = std::env::var("SEAL_LSP_TEST_HOVER_DEADLINE_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_tokens_delay = std::env::var("SEAL_LSP_TEST_SEMANTIC_TOKENS_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_loader_delay = std::env::var("SEAL_LSP_TEST_LOADER_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_loader_read_delay = std::env::var("SEAL_LSP_TEST_LOADER_READ_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let test_loader_failure = std::env::var("SEAL_LSP_TEST_LOADER_FAIL")
            .ok()
            .filter(|value| !value.is_empty());
        let pool = TaskPool::new(threads)?;
        let checker_supervisor = CheckerSupervisor::new(events.clone(), logger.clone())?;
        let loader = Loader::new(
            events.clone(),
            logger.clone(),
            test_loader_delay,
            test_loader_read_delay,
            test_loader_failure,
        )?;
        let serializer =
            SerializationWorker::new(outgoing.clone(), events.clone(), logger.clone())?;
        Ok(Self {
            lifecycle: Lifecycle::Uninitialized,
            encoding: PositionEncoding::Utf16,
            host: AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new()),
            pool,
            checker_supervisor,
            loader,
            load_generation: 0,
            pending_load_generation: None,
            load_requests: 0,
            stale_loads: 0,
            loads_installed: 0,
            load_failures: 0,
            last_load_warnings: 0,
            last_load_error: None,
            reload_waiters: Vec::new(),
            deferred_requests: VecDeque::new(),
            watched_batch_counter: 0,
            pending_check: None,
            events,
            outgoing,
            transport_limits,
            transport_failed: false,
            forced_close_due: None,
            actor_failed: false,
            logger,
            serializer,
            freshness_epoch: Arc::new(AtomicU64::new(0)),
            publish_generations: BTreeMap::new(),
            next_publish_generation: 0,
            in_flight: HashMap::new(),
            pending_diagnostics: BTreeMap::new(),
            running_diagnostics: HashMap::new(),
            published: BTreeMap::new(),
            check_lists: BTreeMap::new(),
            checker: None,
            check_generation: 0,
            checker_epoch: 0,
            last_check_duration_ms: 0,
            last_check_error: None,
            sweep: None,
            header_pass_due: None,
            header_pass_running: false,
            header_pass_views: VecDeque::new(),
            header_pass_active: None,
            views_released: 0,
            generation: 0,
            initialized: false,
            pull_diagnostics: false,
            refresh_support: false,
            inlay_hint_support: false,
            inlay_refresh_support: false,
            inlay_hint_requests: 0,
            inlay_hint_hints: 0,
            last_inlay_hint_ms: 0,
            inlay_not_ready: 0,
            inlay_stale_retries: 0,
            inlay_groups: HashMap::new(),
            inlay_cache: crate::inlay_hints::InlayHintCache::default(),
            inlay_refresh_requests: 0,
            inlay_failure_refresh: None,
            inlay_refresh_due: None,
            inlay_refresh_warned: false,
            open_files: BTreeSet::new(),
            documents: DocumentTable::default(),
            sync_limits: SyncLimits::default(),
            document_warnings: 0,
            document_failures: 0,
            ignored_sync_updates: 0,
            stale_document_versions: 0,
            desync_transitions: 0,
            rejected_transitions: 0,
            token_requests: 0,
            last_token_ms: 0,
            token_deltas: 0,
            folding_requests: 0,
            last_folding_ms: 0,
            selection_requests: 0,
            last_selection_ms: 0,
            completion_client: CompletionClient::default(),
            completion_requests: 0,
            completion_items: 0,
            last_completion_ms: 0,
            completion_incomplete: 0,
            completion_coalesced: 0,
            completion_resolved: 0,
            completion_auto_imports: 0,
            last_completion_deadline: false,
            completion_cache: completion_protocol::CompletionCache::default(),
            completion_groups: HashMap::new(),
            completion_leaders: HashMap::new(),
            signature_client: crate::signature::SignatureClient::default(),
            signature_docs: Arc::new(crate::signature::SignatureDocCache::default()),
            signature_help_requests: 0,
            signature_help_signatures: 0,
            last_signature_help_ms: 0,
            last_signature_help_deadline: false,
            hover_markdown: true,
            hover_requests: 0,
            last_hover_ms: 0,
            hover_truncations: 0,
            hover_actions_supported: false,
            hover_actions_rendered: 0,
            last_hover_deadline: false,
            watched_batches: 0,
            watched_changes: 0,
            watched_reloads: 0,
            tokens: HashMap::new(),
            token_order: VecDeque::new(),
            token_bytes: 0,
            next_server_request: 0,
            config: Config::default(),
            diagnostics_failures: 0,
            body_queries: 0,
            body_diagnostics: 0,
            open_documents_reevaluated: 0,
            last_diagnostic_error: None,
            shutdown_received: false,
            exit_requested: false,
            generated: HashMap::new(),
            generated_files: HashMap::new(),
            generated_revision: 0,
            metrics_trace,
            test_completion_delay,
            test_completion_deadline,
            test_hover_deadline,
            test_tokens_delay,
            started: Instant::now(),
        })
    }

    fn main_loop(&mut self, events: &EventReceiver) -> ExitCode {
        loop {
            if self.exit_requested {
                break;
            }
            match self.next_wakeup() {
                Some(delay) => match events.recv_timeout(delay) {
                    Ok(event) => self.handle_event(event),
                    Err(RecvTimeoutError::Timeout) => self.run_due_work(),
                    Err(RecvTimeoutError::Closed) => break,
                },
                None => match events.recv() {
                    Ok(event) => self.handle_event(event),
                    Err(_) => break,
                },
            }
        }
        self.exit_code()
    }

    /// Stops the actors with bounded joins and reports whether everything
    /// stopped cleanly.
    fn shutdown(&mut self) -> bool {
        self.cancel_all();
        self.clear_tokens();
        self.clear_inlay_hints();
        self.completion_cache.clear();
        self.signature_docs.clear();
        while let Some(request) = self.deferred_requests.pop_front() {
            self.respond_error(
                &request.id,
                error_codes::REQUEST_CANCELLED,
                "request cancelled",
            );
        }
        let loader_stopped = self.loader.shutdown(self.transport_limits.join_timeout);
        if !loader_stopped {
            self.actor_failed = true;
            self.logger
                .error("the loader did not stop before the join deadline");
        }
        let checker_stopped = self
            .checker_supervisor
            .stop_and_wait(self.transport_limits.join_timeout);
        if !checker_stopped {
            self.actor_failed = true;
            self.logger
                .error("the checker actor did not stop before the join deadline");
        }
        let serializer_stopped = self.serializer.shutdown(self.transport_limits.join_timeout);
        if !serializer_stopped {
            self.actor_failed = true;
            self.logger
                .error("the serializer actor did not stop before the join deadline");
        }
        let supervisor_joined = self
            .checker_supervisor
            .shutdown(self.transport_limits.join_timeout);
        if !supervisor_joined {
            self.actor_failed = true;
            self.logger
                .error("the checker supervisor did not join before the deadline");
        }
        let pool_joined = self.pool.shutdown(self.transport_limits.join_timeout);
        if !pool_joined {
            self.actor_failed = true;
            self.logger
                .error("analysis workers did not finish before the join deadline");
        }
        self.outgoing.close();
        loader_stopped && checker_stopped && supervisor_joined && pool_joined && !self.actor_failed
    }

    fn handle_event(&mut self, event: Event) {
        let _trace = TraceScope::new("event");
        match event {
            Event::Incoming(message) => self.dispatch(message),
            Event::TaskFinished(outcome) => {
                self.finish(*outcome);
                self.enforce_view_budget();
            }
            Event::CheckerStarted { generation, .. } => self.checker_started(generation),
            Event::CheckerFinished {
                generation,
                root,
                package,
                status,
                lines,
                truncated,
                stderr,
                timed_out,
                started,
            } => self.checker_finished(
                generation, root, package, status, lines, truncated, stderr, timed_out, started,
            ),
            Event::CheckerFailed {
                generation, error, ..
            } => self.checker_failed(generation, error),
            Event::ProjectLoaded { generation, result } => {
                self.project_loaded(generation, result);
            }
            Event::WatchedFilesRead { batch_id, batch } => {
                self.watched_files_read(batch_id, batch);
            }
            Event::SaveRead { path, state } => self.save_read(&path, state),
            Event::DroppedSync { uri } => self.handle_dropped_sync(uri),
            Event::TransportFailure { reason } => {
                self.transport_failed = true;
                self.logger.error(format!("transport failed: {reason}"));
                self.cancel_all();
                self.exit_requested = true;
            }
            Event::OutgoingOverflow { reason } => {
                if self.forced_close_due.is_none() {
                    self.transport_failed = true;
                    self.logger.error(format!(
                        "closing the connection after an overflow: {reason}"
                    ));
                    self.cancel_all();
                    self.checker_supervisor.stop();
                    self.forced_close_due =
                        Some(Instant::now() + self.transport_limits.outgoing_grace);
                }
            }
            Event::ReaderClosed => self.exit_requested = true,
        }
        self.flush_metrics_traces();
    }

    /// Logs drained per-request stage traces when tracing is enabled.
    fn flush_metrics_traces(&self) {
        if !self.metrics_trace {
            return;
        }
        for trace in seal_metrics::drain_traces() {
            let events = trace
                .events
                .iter()
                .map(|sample| format!("{}={}us", sample.stage, sample.ns / 1_000))
                .collect::<Vec<_>>()
                .join(",");
            self.logger
                .debug(format!("trace {}: {events}", trace.label));
        }
    }

    fn exit_code(&self) -> ExitCode {
        if self.shutdown_received && !self.transport_failed && !self.actor_failed {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        }
    }

    fn next_wakeup(&self) -> Option<Duration> {
        let now = Instant::now();
        let diagnostics = self
            .pending_diagnostics
            .iter()
            .filter(|(file, _)| !self.running_diagnostics.contains_key(file))
            .map(|(_, pending)| pending.due.saturating_duration_since(now))
            .min();
        let header = self
            .header_pass_due
            .filter(|_| !self.header_pass_running && self.header_pass_views.is_empty())
            .map(|due| due.saturating_duration_since(now));
        let sweep = self
            .sweep
            .as_ref()
            .filter(|queue| !queue.is_empty())
            .filter(|_| self.running_diagnostics.len() < MAX_DIAGNOSTIC_TASKS)
            .map(|_| Duration::ZERO);
        let forced_close = self
            .forced_close_due
            .map(|due| due.saturating_duration_since(now));
        let refresh = self
            .inlay_refresh_due
            .as_ref()
            .map(|pending| pending.due.saturating_duration_since(now));
        [diagnostics, header, sweep, forced_close, refresh]
            .into_iter()
            .flatten()
            .min()
    }

    /// Runs the work whose deadline elapsed.
    fn run_due_work(&mut self) {
        self.schedule_due_diagnostics();
        self.maybe_spawn_header_pass();
        self.pump_sweep();
        if self
            .forced_close_due
            .is_some_and(|due| Instant::now() >= due)
        {
            self.logger
                .error("connection close grace expired; stopping");
            self.exit_requested = true;
        }
        self.run_due_inlay_refresh();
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
                Some(id) => self.send_prepared(PreparedMessage::error(id, error)),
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
        if self.host.project().is_none()
            && self.pending_load_generation.is_some()
            && !matches!(method, "shutdown" | "seal/status" | "seal/reloadProject")
        {
            self.deferred_requests.push_back(DeferredRequest {
                id: id.clone(),
                method: method.to_owned(),
                params,
            });
            return;
        }
        self.sync_generated();
        match method {
            "shutdown" => {
                self.lifecycle = Lifecycle::ShuttingDown;
                self.shutdown_received = true;
                self.cancel_all();
                while let Some(request) = self.deferred_requests.pop_front() {
                    self.respond_error(
                        &request.id,
                        error_codes::REQUEST_CANCELLED,
                        "request cancelled",
                    );
                }
                self.clear_tokens();
                self.clear_inlay_hints();
                self.completion_cache.clear();
                self.stop_checker_wait();
                self.respond(id.clone(), serde_json::Value::Null);
            }
            "textDocument/documentSymbol" => self.document_symbols(id, params),
            "textDocument/foldingRange" => self.folding_ranges(id, params),
            "textDocument/selectionRange" => self.selection_ranges(id, params),
            "textDocument/semanticTokens/full" => self.semantic_tokens_full(id, params),
            "textDocument/semanticTokens/full/delta" => self.semantic_tokens_delta(id, params),
            "textDocument/definition" => {
                self.navigation_request(id, params, NavigationFeature::Definition)
            }
            "textDocument/declaration" => {
                self.navigation_request(id, params, NavigationFeature::Declaration)
            }
            "textDocument/typeDefinition" => {
                self.navigation_request(id, params, NavigationFeature::TypeDefinition)
            }
            "textDocument/completion" => self.completion_request(id, params),
            "completionItem/resolve" => self.completion_resolve(id, params),
            "textDocument/hover" => self.hover_request(id, params),
            "textDocument/inlayHint" => self.inlay_hint_request(id, params),
            "textDocument/signatureHelp" => self.signature_help_request(id, params),
            "textDocument/codeAction" => self.code_action_request(id, params),
            "textDocument/codeLens" => self.code_lens_request(id, params),
            "textDocument/diagnostic" => self.document_diagnostic(id, params),
            "seal/expansionDocument" => self.expansion_document_request(id, params),
            "seal/status" => self.status(id),
            "seal/reloadProject" => self.reload_project(id),
            other => self.respond_error(
                id,
                error_codes::METHOD_NOT_FOUND,
                format!("unknown method `{other}`"),
            ),
        }
    }

    fn handle_notification(&mut self, method: &str, params: Option<Box<RawValue>>) {
        if method == "exit" {
            self.stop_checker();
            self.clear_tokens();
            self.clear_inlay_hints();
            self.completion_cache.clear();
            self.exit_requested = true;
            return;
        }
        if self.lifecycle != Lifecycle::Running {
            self.logger
                .debug(format!("ignoring `{method}` outside the running lifecycle"));
            return;
        }
        match method {
            "initialized" => {
                self.initialized = true;
                self.restart_diagnostics();
                self.notify_check_status();
                self.request_inlay_refresh();
            }
            "workspace/didChangeConfiguration" => self.change_configuration(params),
            "$/cancelRequest" => self.cancel_request(params),
            "textDocument/didOpen" => self.did_open(params),
            "textDocument/didChange" => self.did_change(params),
            "textDocument/didClose" => self.did_close(params),
            "textDocument/didSave" => self.did_save(params),
            "workspace/didChangeWorkspaceFolders" => self.change_workspace_folders(params),
            "workspace/didChangeWatchedFiles" => self.did_change_watched_files(params),
            "/setTrace" => {}
            other => self
                .logger
                .debug(format!("ignoring notification `{other}`")),
        }
    }

    #[allow(deprecated)]
    fn initialize(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let refresh_support = capabilities::workspace_refresh_support(params.as_deref());
        let hover_actions = capabilities::hover_command_links(params.as_deref());
        let (inlay_hint_support, inlay_refresh_support) =
            capabilities::inlay_hint_support(params.as_deref());
        let params: InitializeParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let (config, warnings) =
            Config::from_initialization(params.initialization_options.as_ref());
        for warning in warnings {
            self.logger.warn(warning);
        }
        self.config = config;
        self.encoding = negotiate(&params.capabilities);
        self.completion_client = CompletionClient::from_capabilities(&params.capabilities);
        self.signature_client =
            crate::signature::SignatureClient::from_capabilities(&params.capabilities);
        self.hover_markdown = params
            .capabilities
            .text_document
            .as_ref()
            .and_then(|document| document.hover.as_ref())
            .and_then(|hover| hover.content_format.as_ref())
            .is_none_or(|formats| formats.contains(&MarkupKind::Markdown));
        self.hover_actions_supported = hover_actions;
        self.inlay_hint_support = inlay_hint_support;
        self.inlay_refresh_support = inlay_refresh_support;
        self.pull_diagnostics = params
            .capabilities
            .text_document
            .as_ref()
            .and_then(|capabilities| capabilities.diagnostic.as_ref())
            .is_some();
        self.refresh_support = refresh_support;
        if self.pull_diagnostics && !self.refresh_support {
            self.logger.warn(
                "the client pulls diagnostics without refresh support; on-save results appear \
                 on its next pull",
            );
        }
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
        self.host.set_workspace(workspace.clone());
        self.lifecycle = Lifecycle::Running;
        self.start_load(&workspace);
        let result = InitializeResult {
            capabilities: server_capabilities(self.encoding, self.inlay_hint_support),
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

    fn folding_ranges(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: FoldingRangeParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => return self.respond_empty_folding(id),
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let token = CancellationToken::new().with_deadline(feature_deadline(FOLDING_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.folding_requests += 1;
        self.spawn_folding(id.clone(), file, token, 0, Instant::now());
    }

    fn spawn_folding(
        &mut self,
        id: RequestId,
        file: FileId,
        token: CancellationToken,
        attempts: u32,
        started: Instant,
    ) {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.folding_ranges(file, &token);
                let outcome = prepare_outcome(result, &freshness, &token, |ranges| {
                    let response = match (ranges, vfs.line_index(file).or(fallback)) {
                        (Some(ranges), Some(index)) => {
                            let (ranges, truncated) =
                                convert::folding_ranges(&index, encoding, &ranges);
                            let _ = truncated;
                            ranges
                        }
                        _ => Vec::new(),
                    };
                    PreparedMessage::result(message_id, response)
                });
                TaskOutcome::Folding {
                    id: task_id.clone(),
                    file,
                    outcome,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn code_lens_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: CodeLensParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => return self.respond_empty_code_lens(id),
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let token =
            CancellationToken::new().with_deadline(feature_deadline(EXPANSION_LENS_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_expansion_targets(id.clone(), file, token, 0);
    }

    fn spawn_expansion_targets(
        &mut self,
        id: RequestId,
        file: FileId,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let view = handle.stamp().view;
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = (|| {
                    let targets = snapshot.expansion_targets(file, &token)?;
                    let path = if file.is_synthetic() {
                        snapshot.expansion_path(file, &token)?
                    } else {
                        None
                    };
                    Ok((targets, path))
                })();
                let mut generated = Vec::new();
                let outcome = prepare_outcome(result, &freshness, &token, |(targets, path)| {
                    let (caller, base) = match path {
                        Some(path) => (path.caller, path.steps),
                        None => (file, Vec::new()),
                    };
                    let (selected, truncated) = expansion_protocol::select_targets(&targets);
                    if truncated {
                        increment(Counter::ExpansionLensTruncations);
                    }
                    let rendered = match (vfs.path(caller), vfs.line_index(file).or(fallback)) {
                        (Some(caller_path), Some(index)) => expansion_protocol::lenses(
                            &index,
                            encoding,
                            caller_path,
                            &base,
                            &selected,
                        ),
                        _ => Vec::new(),
                    };
                    for (lens, target) in rendered.iter().zip(&selected) {
                        let Ok(index) = LineIndex::new(Arc::clone(&target.text)) else {
                            continue;
                        };
                        generated.push((
                            lens.uri.clone(),
                            GeneratedDocument {
                                file: target.file,
                                producer: file,
                                name: target.name.clone(),
                                text: Arc::clone(&target.text),
                                index: Arc::new(index),
                            },
                        ));
                    }
                    let lenses: Vec<CodeLens> =
                        rendered.into_iter().map(|lens| lens.lens).collect();
                    PreparedMessage::result(message_id, lenses)
                });
                TaskOutcome::ExpansionTargets {
                    id: task_id.clone(),
                    file,
                    outcome,
                    generated,
                    view,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    /// Answers with the text of a generated document.
    ///
    /// The client names the document by the address the server handed out, so
    /// the answer is the text of the revision that address belongs to. An
    /// address this revision never handed out, or one an edit invalidated,
    /// answers `null` instead of another document's text.
    fn expansion_document_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: expansion_protocol::TargetArgument = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some(document) =
            crate::document::canonical(&params.uri).and_then(|key| self.generated.get(&key))
        else {
            return self.respond_null(id);
        };
        let name = document.name.clone();
        let text = Arc::clone(&document.text);
        let file = document.file;
        let stamp = self.file_stamp(file);
        let token =
            CancellationToken::new().with_deadline(feature_deadline(EXPANSION_DOCUMENT_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let prepared = if let Err(outcome) = freshness.check(&token) {
                    outcome
                } else {
                    match token.guard(|| {
                        seal_cancel::checkpoint();
                        PreparedMessage::result(
                            message_id,
                            expansion_protocol::Document {
                                name,
                                text: text.to_string(),
                            },
                        )
                    }) {
                        Err(reason) => PreparedOutcome::Cancelled(reason),
                        Ok(Err(error)) => PreparedOutcome::failed(error),
                        Ok(Ok(message)) => match freshness.check(&token) {
                            Err(outcome) => outcome,
                            Ok(()) => PreparedOutcome::ready(message),
                        },
                    }
                };
                TaskOutcome::ExpansionDocument {
                    id: task_id.clone(),
                    outcome: prepared,
                    stamp,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn selection_ranges(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: SelectionRangeParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => return self.respond_empty_selection(id),
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let index = document.index;
        let offsets = params
            .positions
            .iter()
            .map(|position| index.offset(position.line, position.character, self.encoding))
            .collect::<Vec<_>>();
        if offsets.is_empty() {
            return self.respond_empty_selection(id);
        }
        let token = CancellationToken::new().with_deadline(feature_deadline(SELECTION_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.selection_requests += 1;
        self.spawn_selection(id.clone(), file, offsets, token, 0, Instant::now());
    }

    fn spawn_selection(
        &mut self,
        id: RequestId,
        file: FileId,
        offsets: Vec<u32>,
        token: CancellationToken,
        attempts: u32,
        started: Instant,
    ) {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = (|| {
                    let mut chains = Vec::with_capacity(offsets.len());
                    let mut has_text = true;
                    for offset in &offsets {
                        match snapshot.selection_ranges(file, *offset, &token) {
                            Ok(Some(chain)) => chains.push(chain),
                            Ok(None) => {
                                has_text = false;
                                break;
                            }
                            Err(reason) => return Err(reason),
                        }
                    }
                    Ok(has_text.then_some(chains))
                })();
                let outcome = prepare_outcome(result, &freshness, &token, |chains| {
                    let response = match (chains, vfs.line_index(file).or(fallback)) {
                        (Some(chains), Some(index)) => {
                            let (ranges, _) = convert::selection_ranges(&index, encoding, &chains);
                            ranges
                        }
                        _ => Vec::new(),
                    };
                    PreparedMessage::result(message_id, response)
                });
                TaskOutcome::Selection {
                    id: task_id.clone(),
                    file,
                    offsets,
                    outcome,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn document_symbols(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: DocumentSymbolParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => return self.respond_empty_symbols(id),
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let token = CancellationToken::new().with_deadline(feature_deadline(SYMBOL_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_symbols(id.clone(), file, token, 0);
    }

    fn spawn_symbols(
        &mut self,
        id: RequestId,
        file: FileId,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.document_symbols(file, &token);
                let outcome = prepare_outcome(result, &freshness, &token, |symbols| {
                    let response = match vfs.line_index(file).or(fallback) {
                        Some(index) => {
                            let (symbols, _) =
                                convert::document_symbols(&index, encoding, &symbols);
                            DocumentSymbolResponse::Nested(symbols)
                        }
                        None => DocumentSymbolResponse::Nested(Vec::new()),
                    };
                    PreparedMessage::result(message_id, response)
                });
                TaskOutcome::Symbols {
                    id: task_id.clone(),
                    file,
                    outcome,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn finish(&mut self, outcome: TaskOutcome) {
        match outcome {
            TaskOutcome::Symbols {
                id,
                file,
                outcome,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(SYMBOL_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_symbols(id, file, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::Folding {
                id,
                file,
                outcome,
                stamp,
                attempts,
                started,
            } => {
                self.last_folding_ms = started.elapsed().as_millis() as u64;
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(FOLDING_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_folding(id, file, token, attempts + 1, started);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::ExpansionDocument { id, outcome, stamp } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                match self.gate_decision(stamp, Some(&entry), 1) {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry | GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::ExpansionTargets {
                id,
                file,
                outcome,
                generated,
                view,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(EXPANSION_LENS_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_expansion_targets(id, file, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => {
                        if outcome.is_ready() {
                            let files: Vec<FileId> = generated
                                .iter()
                                .map(|(_, document)| document.file)
                                .collect();
                            self.host.register_generated(view, files);
                            for (uri, document) in generated {
                                self.host
                                    .register_generated_producer(document.file, document.producer);
                                self.record_generated(&uri, document);
                            }
                        }
                        self.finish_prepared(&id, outcome);
                    }
                }
            }
            TaskOutcome::Selection {
                id,
                file,
                offsets,
                outcome,
                stamp,
                attempts,
                started,
            } => {
                self.last_selection_ms = started.elapsed().as_millis() as u64;
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(SELECTION_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_selection(id, file, offsets, token, attempts + 1, started);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::InlayHints {
                file,
                result,
                replies,
                stamp,
                retries,
                incomplete_retried,
                started,
            } => {
                // An attempt for a state a newer request already replaced is
                // abandoned: its group is gone or describes other waiters.
                let Some(group) = self.inlay_groups.get(&file) else {
                    return;
                };
                if group.stamp != stamp {
                    return;
                }
                let Some(group) = self.inlay_groups.remove(&file) else {
                    return;
                };
                let group_config = group.config;
                self.last_inlay_hint_ms = started.elapsed().as_millis() as u64;
                let mut active = Vec::with_capacity(group.waiters.len());
                for waiter in group.waiters {
                    if self.in_flight.remove(&waiter.id).is_none() {
                        increment(Counter::DroppedResults);
                        continue;
                    }
                    match waiter.token.reason() {
                        Some(reason) => self.respond_cancelled(&waiter.id, reason),
                        None => active.push(waiter),
                    }
                }
                if self.shutdown_received || self.exit_requested {
                    for waiter in active {
                        self.respond_cancelled(&waiter.id, Cancelled::Requested);
                    }
                    return;
                }
                let fresh = self.current_stamp(stamp) == stamp;
                let retry = |server: &mut Self, active: Vec<InlayHintWaiter>, stale: bool| {
                    if stale {
                        server.inlay_stale_retries += 1;
                    } else {
                        server.inlay_not_ready += 1;
                    }
                    if retries == 0 {
                        for waiter in &active {
                            server.in_flight.insert(
                                waiter.id.clone(),
                                InFlight::new(file, waiter.token.clone()),
                            );
                        }
                        server.start_inlay_group(
                            file,
                            active,
                            started,
                            retries + 1,
                            incomplete_retried,
                        );
                    } else {
                        server.fail_inlay_hints(active);
                    }
                };
                match result {
                    Ok(Some(hints)) if hints.complete && fresh => {
                        let host = &self.host;
                        self.inlay_cache
                            .insert(file, stamp, Arc::clone(&hints), |file| {
                                host.vfs().is_open(file)
                            });
                        self.answer_inlay_hints(
                            file,
                            hints,
                            active,
                            replies,
                            group_config,
                            retries,
                        );
                    }
                    Ok(Some(hints)) if hints.complete => retry(self, active, true),
                    Ok(Some(_)) => {
                        self.inlay_not_ready += 1;
                        if !incomplete_retried && retries == 0 {
                            self.inlay_stale_retries += 1;
                            for waiter in &active {
                                self.in_flight.insert(
                                    waiter.id.clone(),
                                    InFlight::new(file, waiter.token.clone()),
                                );
                            }
                            self.start_inlay_group(file, active, started, retries, true);
                        } else {
                            self.fail_inlay_hints(active);
                        }
                    }
                    Ok(None) if fresh => {
                        self.inlay_hint_hints = 0;
                        for waiter in active {
                            self.respond_empty_inlay_hints(&waiter.id);
                        }
                    }
                    Ok(None) => retry(self, active, true),
                    Err(Cancelled::Stale) => retry(self, active, true),
                    Err(Cancelled::Deadline) => {
                        // The shared budget expired. A cold semantic snapshot
                        // can outlive the first budget; the retry reuses the
                        // snapshot the first attempt populated.
                        if retries == 0 {
                            retry(self, active, false);
                        } else {
                            for waiter in active {
                                self.respond_cancelled(&waiter.id, Cancelled::Deadline);
                            }
                        }
                    }
                    Err(Cancelled::Requested) => {
                        for waiter in active {
                            self.respond_cancelled(&waiter.id, Cancelled::Requested);
                        }
                    }
                }
            }
            TaskOutcome::Navigation {
                id,
                feature,
                file,
                offset,
                outcome,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(NAVIGATION_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_navigation(id, feature, file, offset, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::Completion {
                id,
                file,
                offset,
                key,
                outcome,
                present,
                items,
                auto_imports,
                is_incomplete,
                cache,
                stamp,
                attempts,
                started,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                self.last_completion_ms = started.elapsed().as_millis() as u64;
                let deadline_expired = entry.token.deadline_expired();
                let requested = entry.token.is_requested();
                let hard_expired = entry.token.hard_deadline_expired();
                let deadline_retry =
                    completion_deadline_retry(attempts, requested, deadline_expired);
                self.last_completion_deadline = deadline_expired;
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                        if let Some(group) = self.take_completion_group(key) {
                            self.resume_completion_group(key, group.followers);
                        }
                    }
                    GateDecision::Retry => {
                        let options = self.completion_options();
                        self.rekey_completion_group(key, file, offset, options);
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(COMPLETION_COLD_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_completion(
                            id,
                            CompletionAttempt {
                                file,
                                offset,
                                options,
                                token,
                                attempts: attempts + 1,
                                started,
                            },
                        );
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                        self.cancel_completion_followers(key, Cancelled::Stale);
                    }
                    GateDecision::Accept => match outcome {
                        PreparedOutcome::Cancelled(reason) => {
                            if deadline_retry {
                                let token = CancellationToken::new()
                                    .with_deadline(feature_deadline(COMPLETION_COLD_DEADLINE));
                                self.in_flight
                                    .insert(id.clone(), InFlight::new(file, token.clone()));
                                self.spawn_completion(
                                    id,
                                    CompletionAttempt {
                                        file,
                                        offset,
                                        options: self.completion_options(),
                                        token,
                                        attempts: attempts + 1,
                                        started,
                                    },
                                );
                            } else {
                                self.respond_cancelled(&id, reason);
                                if requested {
                                    if let Some(group) = self.take_completion_group(key) {
                                        self.resume_completion_group(key, group.followers);
                                    }
                                } else {
                                    self.cancel_completion_followers(key, reason);
                                }
                            }
                        }
                        outcome => {
                            if outcome.is_ready() {
                                self.last_completion_deadline =
                                    self.last_completion_deadline && present && is_incomplete;
                                if self.last_completion_deadline && attempts == 0 {
                                    let token = CancellationToken::new()
                                        .with_deadline(feature_deadline(COMPLETION_COLD_DEADLINE));
                                    self.in_flight
                                        .insert(id.clone(), InFlight::new(file, token.clone()));
                                    self.spawn_completion(
                                        id,
                                        CompletionAttempt {
                                            file,
                                            offset,
                                            options: self.completion_options(),
                                            token,
                                            attempts: attempts + 1,
                                            started,
                                        },
                                    );
                                    return;
                                }
                                let hard_partial = self.last_completion_deadline
                                    && present
                                    && is_incomplete
                                    && hard_expired;
                                if hard_partial {
                                    self.respond_cancelled(&id, Cancelled::Deadline);
                                    self.cancel_completion_followers(key, Cancelled::Deadline);
                                    return;
                                }
                                let empty_partial = self.last_completion_deadline
                                    && present
                                    && is_incomplete
                                    && items == 0;
                                if empty_partial {
                                    self.respond_cancelled(&id, Cancelled::Deadline);
                                    self.finish_completion_followers(key, None, false);
                                    return;
                                }
                                let mut cached = None;
                                if present {
                                    // A partial list depends on where the deadline
                                    // stopped the collectors; serving it again at
                                    // the same position would keep answering less
                                    // than the warmed analysis can offer.
                                    if let Some(cache) = cache
                                        && !is_incomplete
                                    {
                                        cached = Some(Arc::clone(&cache));
                                        self.completion_cache.insert(key, cache);
                                    }
                                    self.completion_items = items as u64;
                                    self.completion_auto_imports += auto_imports as u64;
                                    if is_incomplete {
                                        self.completion_incomplete += 1;
                                    }
                                } else {
                                    self.completion_items = 0;
                                }
                                self.finish_completion_followers(key, cached.as_ref(), !present);
                            } else {
                                self.finish_completion_followers(key, None, true);
                            }
                            self.finish_prepared(&id, outcome);
                        }
                    },
                }
            }
            TaskOutcome::CompletionResolve {
                id,
                file,
                item,
                target,
                outcome,
                resolved,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(COMPLETION_RESOLVE_COLD_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_completion_resolve(id, file, item, target, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => match outcome {
                        PreparedOutcome::Cancelled(reason) => {
                            let requested = entry.token.is_requested();
                            let hard_expired = entry.token.hard_deadline_expired();
                            if reason == Cancelled::Deadline && !requested && attempts == 0 {
                                let token = CancellationToken::new().with_deadline(
                                    feature_deadline(COMPLETION_RESOLVE_COLD_DEADLINE),
                                );
                                self.in_flight
                                    .insert(id.clone(), InFlight::new(file, token.clone()));
                                self.spawn_completion_resolve(
                                    id,
                                    file,
                                    item,
                                    target,
                                    token,
                                    attempts + 1,
                                );
                            } else if reason == Cancelled::Deadline && !requested && !hard_expired {
                                // The soft budget ended both attempts: answer the item
                                // without extra docs instead of surfacing an error.
                                self.respond(id, *item);
                            } else {
                                self.respond_cancelled(&id, reason);
                            }
                        }
                        outcome => {
                            if outcome.is_ready() && resolved {
                                self.completion_resolved += 1;
                            }
                            self.finish_prepared(&id, outcome);
                        }
                    },
                }
            }
            TaskOutcome::Hover {
                id,
                file,
                offset,
                outcome,
                truncated,
                actions,
                stamp,
                attempts,
                started,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                self.last_hover_ms = started.elapsed().as_millis() as u64;
                self.last_hover_deadline = entry.token.deadline_expired();
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new().with_deadline(
                            self.test_hover_deadline
                                .unwrap_or_else(|| feature_deadline(HOVER_DEADLINE)),
                        );
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_hover(id, file, offset, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => {
                        if outcome.is_ready() {
                            self.last_hover_deadline = false;
                            if truncated {
                                self.hover_truncations += 1;
                            }
                            self.hover_actions_rendered += actions as u64;
                        }
                        self.finish_prepared(&id, outcome);
                    }
                }
            }
            TaskOutcome::SignatureHelp {
                id,
                file,
                offset,
                outcome,
                present,
                signatures,
                previous,
                stamp,
                attempts,
                started,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                self.last_signature_help_ms = started.elapsed().as_millis() as u64;
                let requested = entry.token.is_requested();
                let hard_expired = entry.token.hard_deadline_expired();
                self.last_signature_help_deadline = entry.token.deadline_expired();
                let deadline_retry =
                    attempts == 0 && self.last_signature_help_deadline && !requested;
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(SIGNATURE_HELP_COLD_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_signature_help(id, file, offset, previous, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => {
                        let retry = matches!(&outcome, PreparedOutcome::Ready(_))
                            && !present
                            && deadline_retry;
                        let cancelled_retry =
                            matches!(&outcome, PreparedOutcome::Cancelled(_)) && deadline_retry;
                        if retry || cancelled_retry {
                            let token = CancellationToken::new()
                                .with_deadline(feature_deadline(SIGNATURE_HELP_COLD_DEADLINE));
                            self.in_flight
                                .insert(id.clone(), InFlight::new(file, token.clone()));
                            self.spawn_signature_help(
                                id,
                                file,
                                offset,
                                previous,
                                token,
                                attempts + 1,
                            );
                        } else if matches!(
                            &outcome,
                            PreparedOutcome::Cancelled(Cancelled::Deadline)
                        ) && !requested
                            && !hard_expired
                        {
                            self.signature_help_signatures = 0;
                            self.respond_null(&id);
                        } else if matches!(&outcome, PreparedOutcome::Ready(_)) {
                            self.signature_help_signatures = signatures as u64;
                            self.finish_prepared(&id, outcome);
                        } else {
                            self.finish_prepared(&id, outcome);
                        }
                    }
                }
            }
            TaskOutcome::CodeActions {
                id,
                file,
                request,
                outcome,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(feature_deadline(CODE_ACTION_DEADLINE));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_code_actions(id, file, request, token, attempts + 1);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => self.finish_prepared(&id, outcome),
                }
            }
            TaskOutcome::Tokens {
                id,
                file,
                outcome,
                cache,
                remove_cache,
                previous,
                stamp,
                attempts,
                started,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let deadline = self.token_deadline(previous.is_some());
                        let token = CancellationToken::new().with_deadline(deadline);
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        self.spawn_tokens(id, file, token, attempts + 1, started, previous);
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => {
                        if outcome.is_ready() {
                            self.last_token_ms = started.elapsed().as_millis() as u64;
                            if remove_cache {
                                self.remove_tokens(file);
                            }
                            if let Some(data) = cache {
                                self.store_tokens(file, stamp, data);
                            }
                        }
                        self.finish_prepared(&id, outcome);
                    }
                }
            }
            TaskOutcome::PullDiagnostics {
                id,
                file,
                version,
                previous,
                outcome,
                stamp,
                attempts,
            } => {
                let Some(entry) = self.take_in_flight(&id) else {
                    return;
                };
                let decision = self.gate_decision(stamp, Some(&entry), attempts);
                match decision {
                    GateDecision::Cancelled => {
                        self.respond_cancelled(&id, Cancelled::Requested);
                    }
                    GateDecision::Retry => {
                        let token = CancellationToken::new()
                            .with_deadline(self.pull_diagnostic_deadline(file));
                        self.in_flight
                            .insert(id.clone(), InFlight::new(file, token.clone()));
                        let version = self.host.vfs().overlay_version(file);
                        self.spawn_document_diagnostic(
                            id,
                            file,
                            version,
                            previous,
                            token,
                            attempts + 1,
                        );
                    }
                    GateDecision::ContentModified => {
                        self.respond_cancelled(&id, Cancelled::Stale);
                    }
                    GateDecision::Accept => {
                        if outcome.is_ready() && !self.version_matches(file, version) {
                            self.respond_cancelled(&id, Cancelled::Stale);
                        } else {
                            self.finish_prepared(&id, outcome);
                        }
                    }
                }
            }
            TaskOutcome::Diagnostics {
                file,
                version,
                stamp,
                generation,
                header,
                body,
                full,
                result,
                digest,
            } => {
                if self.running_diagnostics.get(&file) == Some(&generation) {
                    self.running_diagnostics.remove(&file);
                }
                let current = generation == self.generation && stamp == self.current_stamp(stamp);
                if current {
                    if let Some(header) = header {
                        self.remember_header(file, header);
                    }
                    if let Some(body) = body {
                        self.body_queries += 1;
                        self.body_diagnostics += body as u64;
                    }
                    match result {
                        Ok(diagnostics) if self.version_matches(file, version) => {
                            self.publish_diagnostics(file, version, diagnostics, digest);
                        }
                        Ok(_) => {}
                        Err(Cancelled::Deadline) => {
                            // A background diagnostic that hit its budget is
                            // rescheduled instead of counted as a failure.
                            self.schedule_file(
                                file,
                                version,
                                full,
                                Instant::now() + Duration::from_millis(50),
                            );
                        }
                        Err(reason) => {
                            self.diagnostics_failures += 1;
                            self.last_diagnostic_error = Some(format!("{reason:?}"));
                        }
                    }
                }
                self.maybe_spawn_pending(file);
                self.maybe_release_view(self.host.view_of(file));
                self.pump_sweep();
            }
            TaskOutcome::HeaderPass {
                stamp,
                generation,
                view,
                result,
            } => {
                self.header_pass_running = false;
                self.header_pass_active = None;
                if generation == self.generation && stamp == self.host.analysis_stamp(view) {
                    match result {
                        Ok(entries) => self.apply_header_pass(entries),
                        Err(Cancelled::Deadline) => {
                            self.header_pass_views.clear();
                            self.header_pass_due = Some(Instant::now() + Duration::from_millis(50));
                        }
                        Err(reason) => {
                            self.diagnostics_failures += 1;
                            self.last_diagnostic_error = Some(format!("{reason:?}"));
                            self.header_pass_views.clear();
                        }
                    }
                } else {
                    self.header_pass_views.clear();
                }
                self.maybe_release_view(view);
                self.spawn_next_header_view();
                self.pump_sweep();
            }
            TaskOutcome::CheckerParsed {
                generation,
                started,
                result,
            } => {
                if generation != self.check_generation {
                    return;
                }
                let CheckerParsedOutcome {
                    lists,
                    truncated_diagnostics,
                    warnings,
                    output_truncated,
                    status,
                    stderr,
                    timed_out,
                } = result;
                if timed_out {
                    seal_metrics::record_stage(Stage::Checker, started.elapsed());
                    let message = format!(
                        "checker timed out after {}s",
                        self.config.check.timeout.as_secs()
                    );
                    self.last_check_error = Some(message.clone());
                    self.logger.warn(message);
                    self.clear_check_lists();
                    self.request_diagnostic_refresh();
                    self.notify_check_status();
                    return;
                }
                let previous: BTreeSet<FileId> = self.check_lists.keys().copied().collect();
                self.check_lists.clear();
                self.check_lists
                    .extend(lists.into_iter().map(|(file, list)| (file, Arc::new(list))));
                let affected: BTreeSet<FileId> = previous
                    .into_iter()
                    .chain(self.check_lists.keys().copied())
                    .collect();
                self.bump_checker_epoch();
                for file in affected {
                    self.publish_union(file);
                }
                self.last_check_duration_ms = started.elapsed().as_millis() as u64;
                seal_metrics::record_stage(Stage::Checker, started.elapsed());
                if truncated_diagnostics > 0 {
                    increment(Counter::DiagnosticTruncations);
                }
                let warning_count = warnings.len();
                for warning in warnings.into_iter().take(8) {
                    self.logger.warn(warning);
                }
                if warning_count > 8 {
                    self.logger.warn(format!(
                        "suppressed {} additional checker parser warnings",
                        warning_count - 8
                    ));
                }
                if output_truncated {
                    self.last_check_error =
                        Some("checker output exceeded the line or byte cap".to_owned());
                }
                if !status.is_some_and(|status| status.success()) {
                    let detail = one_line(&stderr);
                    let status = status.map_or_else(
                        || "an unknown status".to_owned(),
                        |status| status.to_string(),
                    );
                    self.last_check_error = Some(if detail.is_empty() {
                        format!("checker exited with {status}")
                    } else {
                        format!("checker exited with {status}: {detail}")
                    });
                }
                self.request_diagnostic_refresh();
                self.notify_check_status();
            }
            TaskOutcome::Publish {
                file,
                generation,
                result,
            } => {
                if self.publish_generations.get(&file) != Some(&generation) {
                    return;
                }
                if !self.published.contains_key(&file) {
                    return;
                }
                match result {
                    Ok(outcome) => {
                        let message = outcome.message;
                        if let Some(entry) = self.published.get_mut(&file) {
                            if outcome.empty {
                                entry.union = None;
                            } else {
                                entry.union = Some(PublishedList {
                                    digest: outcome.digest,
                                    version: outcome.version,
                                    diagnostics: Arc::new(outcome.diagnostics),
                                });
                            }
                        }
                        if let Some(message) = message {
                            increment(Counter::DiagnosticsPublished);
                            enqueue_prepared(&self.outgoing, &self.events, &self.logger, message);
                        }
                    }
                    Err(error) => {
                        increment(Counter::PreparationFailures);
                        self.logger
                            .error(format!("could not prepare diagnostics for a file: {error}"));
                    }
                }
            }
            TaskOutcome::InlayReply {
                id,
                file,
                range,
                hints,
                config,
                token,
                outcome,
                hints_count,
                attempts,
            } => {
                self.in_flight.remove(&id);
                if matches!(&outcome, PreparedOutcome::Stale) && attempts == 0 {
                    self.in_flight
                        .insert(id.clone(), InFlight::new(file, token.clone()));
                    self.spawn_inlay_reply(InlayReplyTask {
                        id,
                        file,
                        range,
                        hints,
                        config,
                        token,
                        attempts: attempts + 1,
                    });
                } else {
                    if outcome.is_ready() {
                        self.inlay_hint_hints = hints_count;
                    }
                    self.finish_prepared(&id, outcome);
                }
            }
            TaskOutcome::InlayPanicked { file } => {
                let Some(group) = self.inlay_groups.remove(&file) else {
                    return;
                };
                self.logger.error("an inlay-hint task panicked");
                for waiter in group.waiters {
                    self.in_flight.remove(&waiter.id);
                    self.respond_error(&waiter.id, error_codes::INTERNAL_ERROR, "internal error");
                }
                self.schedule_inlay_refresh();
            }
            TaskOutcome::Panicked { id } => {
                if let Some(id) = id {
                    self.in_flight.remove(&id);
                    self.respond_error(&id, error_codes::INTERNAL_ERROR, "internal error");
                    if let Some(key) = self.completion_leaders.remove(&id)
                        && let Some(group) = self.completion_groups.remove(&key)
                    {
                        for follower in group.followers {
                            self.in_flight.remove(&follower.id);
                            self.respond_error(
                                &follower.id,
                                error_codes::INTERNAL_ERROR,
                                "internal error",
                            );
                        }
                    }
                }
            }
        }
    }

    fn respond_empty_symbols(&self, id: &RequestId) {
        self.respond(id.clone(), DocumentSymbolResponse::Nested(Vec::new()));
    }

    fn respond_empty_inlay_hints(&self, id: &RequestId) {
        self.respond(id.clone(), Vec::<LspInlayHint>::new());
    }

    fn respond_empty_folding(&self, id: &RequestId) {
        self.respond(id.clone(), Vec::<lsp_types::FoldingRange>::new());
    }

    fn respond_empty_selection(&self, id: &RequestId) {
        self.send_prepared(PreparedMessage::empty_array_result(id.clone()));
    }

    fn respond_empty_code_lens(&self, id: &RequestId) {
        self.respond(id.clone(), Vec::<CodeLens>::new());
    }

    fn semantic_tokens_full(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: SemanticTokensParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Ok(file) = self.token_file(id, &params.text_document.uri) else {
            return;
        };
        let Some(file) = file else {
            return;
        };
        self.token_requests += 1;
        let deadline = self.token_deadline(false);
        self.start_token_request(id, file, deadline, None);
    }

    fn semantic_tokens_delta(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: SemanticTokensDeltaParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Ok(file) = self.token_file(id, &params.text_document.uri) else {
            return;
        };
        let Some(file) = file else {
            return;
        };
        self.token_deltas += 1;
        // The entry is the array the client holds, so it may describe an older
        // revision: an edit is exactly when a delta is useful. The id is the
        // proof that this is the client's array; a newer entry means the client
        // missed a response and must receive a full answer.
        let previous = self
            .tokens
            .get(&file)
            .filter(|cache| {
                cache.stamp.document.file == file && cache.result_id == params.previous_result_id
            })
            .map(|cache| cache.data.clone());
        let deadline = self.token_deadline(true);
        self.start_token_request(id, file, deadline, previous);
    }

    /// Returns the budget of a token request.
    ///
    /// The test seam that delays a token task extends its budget so the delay
    /// exercises freshness rather than the request deadline.
    fn token_deadline(&self, delta: bool) -> Duration {
        if self.test_tokens_delay.is_some() {
            return Duration::from_secs(10);
        }
        if delta {
            feature_deadline(TOKEN_DELTA_DEADLINE)
        } else {
            feature_deadline(TOKEN_DEADLINE)
        }
    }

    /// Resolves the file of a token request.
    ///
    /// `Ok(None)` means the empty answer was already sent (an unknown file or a
    /// file with no text); `Err(())` means an error response was sent. Keeping
    /// both answers here is what makes the full and delta handlers share the
    /// URI and text checks.
    fn token_file(&mut self, id: &RequestId, uri: &Uri) -> Result<Option<FileId>, ()> {
        match self.document(uri.as_str()) {
            Ok(Some(document)) => Ok(Some(document.file)),
            Ok(None) => {
                self.respond_empty_tokens(id, None);
                Ok(None)
            }
            Err(error) => {
                self.respond_error(id, error_codes::REQUEST_FAILED, error);
                Err(())
            }
        }
    }

    fn start_token_request(
        &mut self,
        id: &RequestId,
        file: FileId,
        deadline: Duration,
        previous: Option<semantic::PackedTokens>,
    ) {
        let token = CancellationToken::new().with_deadline(deadline);
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_tokens(id.clone(), file, token, 0, Instant::now(), previous);
    }

    fn spawn_tokens(
        &mut self,
        id: RequestId,
        file: FileId,
        token: CancellationToken,
        attempts: u32,
        started: Instant,
        previous: Option<semantic::PackedTokens>,
    ) {
        let handle = self.snapshot_handle(file);
        let stamp = self.handle_stamp(&handle, file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let test_delay = self.test_tokens_delay;
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        // A generated document has no VFS file, so its line index comes from
        // the table the server recorded when it handed the address out.
        let generated = self
            .generated_files
            .get(&file)
            .map(|document| Arc::clone(&document.index));
        let task = Task::new(move || {
            if attempts == 0 {
                if let Some(delay) = test_delay {
                    thread::sleep(delay);
                }
            }
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let computed = token.guard(|| {
                    let snapshot = handle.snapshot();
                    let result = snapshot.semantic_tokens(file, &token);
                    let mut cache = None;
                    let mut remove_cache = false;
                    let freshness = freshness.clone();
                    let outcome = match freshness.check(&token) {
                        Err(outcome) => outcome,
                        Ok(()) => match result {
                            Err(reason) => PreparedOutcome::Cancelled(reason),
                            Ok(None) => {
                                remove_cache = true;
                                let result_id = token_result_id(&stamp);
                                let json = semantic::full_result_json(
                                    Some(&result_id),
                                    &semantic::PackedTokens::default(),
                                );
                                let prepared =
                                    PreparedMessage::raw_result_json(message_id.clone(), json);
                                match freshness.check(&token) {
                                    Err(outcome) => outcome,
                                    Ok(()) => match prepared {
                                        Ok(message) => PreparedOutcome::ready(message),
                                        Err(error) => PreparedOutcome::failed(error),
                                    },
                                }
                            }
                            Ok(Some(tokens)) => {
                                let index = snapshot
                                    .vfs()
                                    .line_index(file)
                                    .or_else(|| generated.clone());
                                let packed = match index {
                                    Some(index) => semantic::pack_tokens(&index, encoding, &tokens),
                                    None => Ok(semantic::PackedTokens::default()),
                                };
                                let result_id = token_result_id(&stamp);
                                match packed {
                                    Err(_cap) => {
                                        increment(Counter::SemanticTokenCaps);
                                        cache = Some(semantic::PackedTokens::default());
                                        let json = semantic::full_result_json(
                                            Some(&result_id),
                                            &semantic::PackedTokens::default(),
                                        );
                                        let prepared = PreparedMessage::raw_result_json(
                                            message_id.clone(),
                                            json,
                                        );
                                        match freshness.check(&token) {
                                            Err(outcome) => outcome,
                                            Ok(()) => match prepared {
                                                Ok(message) => PreparedOutcome::ready(message),
                                                Err(error) => PreparedOutcome::failed(error),
                                            },
                                        }
                                    }
                                    Ok(packed) => {
                                        let json = match &previous {
                                            Some(old) => {
                                                match semantic::delta(old.data(), packed.data()) {
                                                    Some(edits) => semantic::delta_result_json(
                                                        Some(&result_id),
                                                        &edits,
                                                    ),
                                                    None => semantic::full_result_json(
                                                        Some(&result_id),
                                                        &packed,
                                                    ),
                                                }
                                            }
                                            None => semantic::full_result_json(
                                                Some(&result_id),
                                                &packed,
                                            ),
                                        };
                                        cache = Some(packed);
                                        let prepared = PreparedMessage::raw_result_json(
                                            message_id.clone(),
                                            json,
                                        );
                                        match freshness.check(&token) {
                                            Err(outcome) => outcome,
                                            Ok(()) => match prepared {
                                                Ok(message) => PreparedOutcome::ready(message),
                                                Err(error) => PreparedOutcome::failed(error),
                                            },
                                        }
                                    }
                                }
                            }
                        },
                    };
                    (outcome, cache, remove_cache)
                });
                let (outcome, cache, remove_cache) = match computed {
                    Ok(tuple) => tuple,
                    Err(reason) => (PreparedOutcome::Cancelled(reason), None, false),
                };
                TaskOutcome::Tokens {
                    id: task_id.clone(),
                    file,
                    outcome,
                    cache,
                    remove_cache,
                    previous,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    /// Stores the array a full or delta response just sent.
    fn store_tokens(&mut self, file: FileId, stamp: FreshnessStamp, data: semantic::PackedTokens) {
        self.remove_tokens(file);
        self.token_bytes += data.bytes();
        let result_id = token_result_id(&stamp);
        self.tokens
            .insert(file, semantic::TokenCache::new(stamp, result_id, data));
        self.token_order.push_back(file);
        let vfs = Arc::clone(self.host.vfs());
        semantic::evict(
            &mut self.token_order,
            &mut self.tokens,
            &mut self.token_bytes,
            |file| vfs.is_open(file),
        );
    }

    /// Drops one file's cached array.
    fn remove_tokens(&mut self, file: FileId) {
        if let Some(entry) = self.tokens.remove(&file) {
            self.token_bytes -= entry.bytes();
        }
        self.token_order.retain(|cached| *cached != file);
    }

    /// Drops every cached array.
    fn clear_tokens(&mut self) {
        self.tokens.clear();
        self.token_order.clear();
        self.token_bytes = 0;
    }

    fn respond_empty_tokens(&self, id: &RequestId, stamp: Option<&FreshnessStamp>) {
        let body = semantic::full_result_json(
            stamp.map(token_result_id).as_deref(),
            &semantic::PackedTokens::default(),
        );
        if let Ok(message) = PreparedMessage::raw_result_json(id.clone(), body) {
            self.send_prepared(message);
        } else {
            self.respond_error(id, error_codes::INTERNAL_ERROR, "internal error");
        }
    }

    fn navigation_request(
        &mut self,
        id: &RequestId,
        params: Option<Box<RawValue>>,
        feature: NavigationFeature,
    ) {
        let params: GotoDefinitionParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some((file, offset)) = self.position(&params.text_document_position_params) else {
            return self.respond(id.clone(), serde_json::Value::Null);
        };
        let token = CancellationToken::new().with_deadline(feature_deadline(NAVIGATION_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_navigation(id.clone(), feature, file, offset, token, 0);
    }

    /// Returns the completion options of the current configuration and client.
    fn completion_options(&self) -> CompletionOptions {
        CompletionOptions {
            snippets: self.config.completion.snippets && self.completion_client.snippets,
            auto_import: self.config.completion.auto_import,
            max_items: self.config.completion.max_items,
            inline_docs: !self.completion_client.resolve,
        }
    }

    fn completion_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: CompletionParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        self.completion_requests += 1;
        if !self.config.completion.enable {
            self.completion_items = 0;
            return self.respond_empty_completion(id);
        }
        let Some((file, offset)) = self.position(&params.text_document_position) else {
            return self.respond_empty_completion(id);
        };
        if self.file_text(file).is_none() {
            return self.respond_empty_completion(id);
        }
        let options = self.completion_options();
        let key = completion_protocol::CompletionKey::new(
            self.file_stamp(file),
            offset,
            options,
            self.completion_client.presentation(),
        );
        if let Some(result) = self.completion_cache.get(&key) {
            self.last_completion_deadline = false;
            self.respond_cached_completion(id.clone(), &result);
            return;
        }
        if let Some(group) = self.completion_groups.get_mut(&key) {
            self.completion_coalesced += 1;
            let token = CancellationToken::new();
            self.in_flight
                .insert(id.clone(), InFlight::new(file, token.clone()));
            group.followers.push(CompletionWaiter {
                id: id.clone(),
                file,
                offset,
                options,
                token,
            });
            return;
        }
        let deadline = self
            .test_completion_deadline
            .unwrap_or_else(|| feature_deadline(COMPLETION_DEADLINE));
        let token = CancellationToken::new().with_deadline(deadline);
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.completion_leaders.insert(id.clone(), key);
        self.completion_groups.insert(
            key,
            CompletionGroup {
                leader: id.clone(),
                followers: Vec::new(),
            },
        );
        self.spawn_completion(
            id.clone(),
            CompletionAttempt {
                file,
                offset,
                options,
                token,
                attempts: 0,
                started: Instant::now(),
            },
        );
    }

    fn spawn_completion(&mut self, id: RequestId, attempt: CompletionAttempt) {
        let CompletionAttempt {
            file,
            offset,
            options,
            token,
            attempts,
            started,
        } = attempt;
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let client = self.completion_client;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let presentation = self.completion_client.presentation();
        let test_delay = self.test_completion_delay;
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let key = completion_protocol::CompletionKey::new(stamp, offset, options, presentation);
        let task = Task::new(move || {
            if attempts == 0 {
                if let Some(delay) = test_delay {
                    thread::sleep(delay);
                }
            }
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.completion(file, offset, options, &token);
                let mut present = false;
                let mut items = 0usize;
                let mut auto_imports = 0usize;
                let mut is_incomplete = false;
                let mut cache: Option<Arc<completion_protocol::PreparedCompletion>> = None;
                let outcome = prepare_outcome(result, &freshness, &token, |result| match result {
                    Some(result) => {
                        present = true;
                        let Some(index) = vfs.line_index(file).or_else(|| fallback.clone()) else {
                            let empty = completion_protocol::empty_response();
                            return Ok(PreparedMessage::raw_result(message_id.clone(), empty.body));
                        };
                        let prepared = Arc::new(completion_protocol::prepare_response(
                            &index, encoding, client, &result,
                        )?);
                        items = prepared.items;
                        auto_imports = prepared.auto_imports;
                        is_incomplete = prepared.is_incomplete;
                        if !prepared.is_incomplete {
                            cache = Some(Arc::clone(&prepared));
                        }
                        Ok(PreparedMessage::raw_result(
                            message_id.clone(),
                            prepared.body.clone(),
                        ))
                    }
                    None => {
                        let empty = completion_protocol::empty_response();
                        Ok(PreparedMessage::raw_result(message_id.clone(), empty.body))
                    }
                });
                TaskOutcome::Completion {
                    id: task_id.clone(),
                    file,
                    offset,
                    key,
                    outcome,
                    present,
                    items,
                    auto_imports,
                    is_incomplete,
                    cache,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
            if self.completion_leaders.remove(&response_id).is_some()
                && let Some(group) = self.completion_groups.remove(&key)
            {
                for follower in group.followers {
                    self.in_flight.remove(&follower.id);
                    self.respond_busy(&follower.id);
                }
            }
        }
    }

    fn completion_resolve(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let item: LspCompletionItem = match parse_params(params) {
            Ok(item) => item,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some(target) = completion_protocol::target(&item) else {
            return self.respond(id.clone(), item);
        };
        let Ok(path) = VfsPath::parse(&target.path) else {
            return self.respond(id.clone(), item);
        };
        let Some(file) = self.host.vfs().file_id(&path) else {
            return self.respond(id.clone(), item);
        };
        let token =
            CancellationToken::new().with_deadline(feature_deadline(COMPLETION_RESOLVE_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_completion_resolve(id.clone(), file, Box::new(item), target, token, 0);
    }

    fn spawn_completion_resolve(
        &mut self,
        id: RequestId,
        file: FileId,
        item: Box<LspCompletionItem>,
        target: CompletionTarget,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let client = self.completion_client;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.resolve_completion(&target, &token);
                let mut resolved = false;
                let outcome = prepare_outcome(result, &freshness, &token, |docs| {
                    resolved = docs.is_some();
                    let mut resolved_item = (*item).clone();
                    completion_protocol::apply_docs(client, &mut resolved_item, docs);
                    PreparedMessage::result(message_id.clone(), resolved_item)
                });
                TaskOutcome::CompletionResolve {
                    id: task_id.clone(),
                    file,
                    item,
                    target,
                    outcome,
                    resolved,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn hover_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: HoverParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some((file, offset)) = self.position(&params.text_document_position_params) else {
            return self.respond(id.clone(), serde_json::Value::Null);
        };
        let token = CancellationToken::new().with_deadline(
            self.test_hover_deadline
                .unwrap_or_else(|| feature_deadline(HOVER_DEADLINE)),
        );
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.hover_requests += 1;
        self.spawn_hover(id.clone(), file, offset, token, 0);
    }

    fn inlay_hint_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: InlayHintParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => return self.respond_empty_inlay_hints(id),
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let index = document.index;
        let text = document.text;
        if text.is_empty() {
            return self.respond_empty_inlay_hints(id);
        }
        self.inlay_hint_requests += 1;
        if !self.config.inlay_hints.enable {
            self.inlay_hint_hints = 0;
            return self.respond_empty_inlay_hints(id);
        }
        let started = Instant::now();
        let stamp = self.file_stamp(file);
        let cached_hints = self.inlay_cache.get(file, &stamp);
        let _ = (&index, &text);
        // The waiter token carries only client cancellation; the shared group
        // token owns the analysis deadline. A deadline on the waiter token
        // would turn a slow analysis into a client cancellation.
        let token = CancellationToken::new();
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        let waiter = InlayHintWaiter {
            id: id.clone(),
            range: params.range,
            token,
        };
        if let Some(hints) = cached_hints {
            let group = InlayHintGroup {
                stamp,
                token: CancellationToken::new(),
                waiters: vec![waiter],
                config: self.config.inlay_hints,
                preloaded: Some(hints),
                started,
                retries: 0,
                incomplete_retried: false,
            };
            self.start_inlay_group_for(file, group);
            return;
        }
        match self.inlay_groups.remove(&file) {
            Some(mut group) if group.stamp == stamp => {
                group.waiters.push(waiter);
                self.inlay_groups.insert(file, group);
            }
            Some(mut group) => {
                // The running task describes a state this request cannot
                // use. Its waiters move to the current state with it.
                group.token.mark_stale();
                group.stamp = stamp;
                group.retries = 0;
                group.incomplete_retried = false;
                group.waiters.push(waiter);
                group.preloaded = None;
                group.config = self.config.inlay_hints;
                self.start_inlay_group_for(file, group);
            }
            None => {
                let group = InlayHintGroup {
                    stamp,
                    token: CancellationToken::new(),
                    waiters: vec![waiter],
                    config: self.config.inlay_hints,
                    preloaded: None,
                    started,
                    retries: 0,
                    incomplete_retried: false,
                };
                self.start_inlay_group_for(file, group);
            }
        }
    }

    /// Starts the analysis task of a group whose fields are already current.
    fn start_inlay_group_for(&mut self, file: FileId, mut group: InlayHintGroup) {
        group.token = CancellationToken::new().with_deadline(feature_deadline(INLAY_HINT_DEADLINE));
        self.inlay_groups.insert(file, group);
        self.spawn_inlay_hints(file);
    }

    /// Starts a retry group for the current state.
    fn start_inlay_group(
        &mut self,
        file: FileId,
        waiters: Vec<InlayHintWaiter>,
        started: Instant,
        retries: u32,
        incomplete_retried: bool,
    ) {
        let stamp = self.file_stamp(file);
        let group = InlayHintGroup {
            stamp,
            token: CancellationToken::new().with_deadline(feature_deadline(INLAY_HINT_DEADLINE)),
            waiters,
            config: self.config.inlay_hints,
            preloaded: None,
            started,
            retries,
            incomplete_retried,
        };
        self.inlay_groups.insert(file, group);
        self.spawn_inlay_hints(file);
    }

    /// Spawns the analysis task of the current group of `file`.
    fn spawn_inlay_hints(&mut self, file: FileId) {
        let (retries, incomplete_retried, started, token, config, preloaded, waiters) = {
            let Some(group) = self.inlay_groups.get(&file) else {
                return;
            };
            let waiters: Vec<(RequestId, CancellationToken, LspRange)> = group
                .waiters
                .iter()
                .map(|waiter| (waiter.id.clone(), waiter.token.clone(), waiter.range))
                .collect();
            (
                group.retries,
                group.incomplete_retried,
                group.started,
                group.token.clone(),
                group.config,
                group.preloaded.clone(),
                waiters,
            )
        };
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let computed = token.guard(|| {
                    let result = match preloaded {
                        Some(hints) => Ok(Some(hints)),
                        None => handle
                            .snapshot()
                            .inlay_hints(file, &token)
                            .map(|hints| hints.map(Arc::new)),
                    };
                    let mut replies = Vec::new();
                    if let Ok(Some(hints)) = &result
                        && hints.complete
                    {
                        let epoch_token = CancellationToken::new();
                        for (waiter_id, waiter_token, range) in waiters {
                            let mut count = 0u64;
                            let prepared = if let Some(reason) = waiter_token.reason() {
                                PreparedOutcome::Cancelled(reason)
                            } else {
                                match freshness.check(&epoch_token) {
                                    Err(outcome) => outcome,
                                    Ok(()) => {
                                        let prepared = match vfs
                                            .line_index(file)
                                            .or_else(|| fallback.clone())
                                        {
                                            Some(index) => {
                                                let request = inlay_range(&index, encoding, range);
                                                crate::inlay_hints::prepare_response(
                                                    waiter_id.clone(),
                                                    &index,
                                                    encoding,
                                                    request,
                                                    hints,
                                                    &config,
                                                )
                                                .map(|prepared| (prepared.message, prepared.count))
                                            }
                                            None => Ok((
                                                PreparedMessage::empty_array_result(
                                                    waiter_id.clone(),
                                                ),
                                                0,
                                            )),
                                        };
                                        match freshness.check(&epoch_token) {
                                            Err(outcome) => outcome,
                                            Ok(()) => match prepared {
                                                Ok((message, hint_count)) => {
                                                    count = hint_count;
                                                    PreparedOutcome::ready(message)
                                                }
                                                Err(error) => PreparedOutcome::failed(error),
                                            },
                                        }
                                    }
                                }
                            };
                            replies.push((waiter_id, prepared, count));
                        }
                    }
                    (result, replies)
                });
                let (result, replies) = match computed {
                    Ok(pair) => pair,
                    Err(reason) => (Err(reason), Vec::new()),
                };
                TaskOutcome::InlayHints {
                    file,
                    result,
                    replies,
                    stamp,
                    retries,
                    incomplete_retried,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::InlayPanicked { file },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            let Some(group) = self.inlay_groups.remove(&file) else {
                return;
            };
            for waiter in group.waiters {
                self.in_flight.remove(&waiter.id);
                self.respond_busy(&waiter.id);
            }
        }
    }

    /// Serializes one late waiter's answer from already cached hints.
    fn spawn_inlay_reply(&mut self, request: InlayReplyTask) {
        let InlayReplyTask {
            id,
            file,
            range,
            hints,
            config,
            token,
            attempts,
        } = request;
        let vfs = Arc::clone(self.host.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let events = self.events.clone();
        let reply_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let mut hints_count = 0u64;
                let prepared = if let Some(reason) = token.reason() {
                    PreparedOutcome::Cancelled(reason)
                } else {
                    match freshness.check(&token) {
                        Err(outcome) => outcome,
                        Ok(()) => match token.guard(|| {
                            let prepared = match vfs.line_index(file).or_else(|| fallback.clone()) {
                                Some(index) => {
                                    let request = inlay_range(&index, encoding, range);
                                    crate::inlay_hints::prepare_response(
                                        reply_id.clone(),
                                        &index,
                                        encoding,
                                        request,
                                        &hints,
                                        &config,
                                    )
                                    .map(|prepared| (prepared.message, prepared.count))
                                }
                                None => {
                                    Ok((PreparedMessage::empty_array_result(reply_id.clone()), 0))
                                }
                            };
                            freshness.check(&token).map(|()| prepared)
                        }) {
                            Err(reason) => PreparedOutcome::Cancelled(reason),
                            Ok(Err(outcome)) => outcome,
                            Ok(Ok(Err(error))) => PreparedOutcome::failed(error),
                            Ok(Ok(Ok((message, count)))) => {
                                hints_count = count;
                                PreparedOutcome::ready(message)
                            }
                        },
                    }
                };
                TaskOutcome::InlayReply {
                    id: reply_id.clone(),
                    file,
                    range,
                    hints: Arc::clone(&hints),
                    config,
                    token,
                    outcome: prepared,
                    hints_count,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(reply_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    /// Answers waiters from one complete, current hint list using prepared replies.
    fn answer_inlay_hints(
        &mut self,
        file: FileId,
        hints: Arc<InlayHints>,
        waiters: Vec<InlayHintWaiter>,
        mut replies: Vec<(RequestId, PreparedOutcome, u64)>,
        config: InlayHintsConfig,
        attempts: u32,
    ) {
        for waiter in waiters {
            let position = replies.iter().position(|(id, _, _)| *id == waiter.id);
            if let Some(position) = position {
                let (id, outcome, count) = replies.swap_remove(position);
                if let PreparedOutcome::Stale = &outcome {
                    self.spawn_inlay_reply(InlayReplyTask {
                        id: waiter.id,
                        file,
                        range: waiter.range,
                        hints: Arc::clone(&hints),
                        config,
                        token: waiter.token,
                        attempts,
                    });
                } else if outcome.is_ready() {
                    self.inlay_hint_hints = count;
                    self.finish_prepared(&id, outcome);
                } else {
                    self.finish_prepared(&id, outcome);
                }
            } else {
                self.spawn_inlay_reply(InlayReplyTask {
                    id: waiter.id,
                    file,
                    range: waiter.range,
                    hints: Arc::clone(&hints),
                    config,
                    token: waiter.token,
                    attempts,
                });
            }
        }
    }

    /// Answers `ContentModified` without ever clearing the editor's hints.
    fn fail_inlay_hints(&mut self, waiters: Vec<InlayHintWaiter>) {
        if waiters.is_empty() {
            return;
        }
        for waiter in waiters {
            self.respond_error(
                &waiter.id,
                error_codes::CONTENT_MODIFIED,
                "the document analysis is not ready; retry after the project settles",
            );
        }
        self.schedule_inlay_refresh();
    }

    fn code_action_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: CodeActionParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some((file, request)) = self.request_range(&params.text_document, params.range) else {
            return self.respond(id.clone(), Vec::<CodeAction>::new());
        };
        let token = CancellationToken::new().with_deadline(feature_deadline(CODE_ACTION_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_code_actions(id.clone(), file, request, token, 0);
    }

    fn document_diagnostic(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: DocumentDiagnosticParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let document = match self.document(params.text_document.uri.as_str()) {
            Ok(Some(document)) => document,
            Ok(None) => {
                return self.respond_empty_pull(id, None, params.previous_result_id.as_deref());
            }
            Err(error) => return self.respond_error(id, error_codes::REQUEST_FAILED, error),
        };
        let file = document.file;
        let version = self.host.vfs().overlay_version(file);
        if !self.config.diagnostics.enable {
            let stamp = self.file_stamp(file);
            return self.respond_empty_pull(id, Some(&stamp), params.previous_result_id.as_deref());
        }
        let token = CancellationToken::new().with_deadline(self.pull_diagnostic_deadline(file));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_document_diagnostic(
            id.clone(),
            file,
            version,
            params.previous_result_id,
            token,
            0,
        );
    }

    /// Maps a protocol document and range to a file and byte range.
    fn request_range(
        &self,
        document: &lsp_types::TextDocumentIdentifier,
        request: lsp_types::Range,
    ) -> Option<(FileId, seal_vfs::TextRange)> {
        let document = self.document(document.uri.as_str()).ok()??;
        let start =
            document
                .index
                .offset(request.start.line, request.start.character, self.encoding);
        let end = document
            .index
            .offset(request.end.line, request.end.character, self.encoding);
        Some((document.file, seal_vfs::TextRange::new(start, end)))
    }

    /// Maps a protocol position to a file and a byte offset.
    fn position(&self, params: &lsp_types::TextDocumentPositionParams) -> Option<(FileId, u32)> {
        let document = self.document(params.text_document.uri.as_str()).ok()??;
        Some((
            document.file,
            document.index.offset(
                params.position.line,
                params.position.character,
                self.encoding,
            ),
        ))
    }

    /// Resolves the document a request names.
    ///
    /// A real file answers from the VFS. A generated document answers from the
    /// table the server filled when it handed the address out, so the main loop
    /// never runs a query to resolve one; an address this revision never handed
    /// out, or one an edit invalidated, answers `None`. A URI of another scheme
    /// is an error the client can fix.
    fn document(&self, uri: &str) -> Result<Option<DocumentRef>, String> {
        match crate::document::parse(uri) {
            Some(crate::document::Address::Real(path)) => {
                if matches!(
                    self.documents.state(&path),
                    DocumentState::Desynchronized | DocumentState::RejectedTooLarge
                ) {
                    return Ok(None);
                }
                let Some(file) = self.host.vfs().file_id(&path) else {
                    return Ok(None);
                };
                let (Some(text), Some(index)) =
                    (self.host.vfs().text(file), self.host.vfs().line_index(file))
                else {
                    return Ok(None);
                };
                Ok(Some(DocumentRef {
                    file,
                    text: Arc::clone(text),
                    index,
                }))
            }
            Some(crate::document::Address::Expansion(_)) => Ok(crate::document::canonical(uri)
                .and_then(|key| self.generated.get(&key))
                .map(|document| DocumentRef {
                    file: document.file,
                    text: Arc::clone(&document.text),
                    index: Arc::clone(&document.index),
                })),
            None => Err(format!("unsupported document URI: {uri}")),
        }
    }

    /// Returns the line index of a file, generated documents included.
    fn line_index(&self, file: FileId) -> Option<Arc<LineIndex>> {
        self.host.vfs().line_index(file).or_else(|| {
            self.generated_files
                .get(&file)
                .map(|document| Arc::clone(&document.index))
        })
    }

    /// Returns the text of a file, generated documents included.
    fn file_text(&self, file: FileId) -> Option<Arc<str>> {
        self.host.vfs().text(file).map(Arc::clone).or_else(|| {
            self.generated_files
                .get(&file)
                .map(|document| Arc::clone(&document.text))
        })
    }

    /// Records a generated document the client can now address.
    fn record_generated(&mut self, uri: &str, document: GeneratedDocument) {
        let Some(key) = crate::document::canonical(uri) else {
            return;
        };
        self.generated_files.insert(document.file, document.clone());
        self.generated.insert(key, document);
    }

    /// Drops the generated documents of a revision the host left behind.
    ///
    /// An address names a call, and an edit can move that call, so the table
    /// belongs to one revision. Clearing it here is what keeps a request from
    /// answering with the text of a document the revision no longer has.
    fn sync_generated(&mut self) {
        let revision = self.host.revision();
        if self.generated_revision != revision {
            self.generated.clear();
            self.generated_files.clear();
            self.generated_revision = revision;
        }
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
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let encoding = self.encoding;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = match feature {
                    NavigationFeature::Definition => snapshot.definition(file, offset, &token),
                    NavigationFeature::Declaration => snapshot.declaration(file, offset, &token),
                    NavigationFeature::TypeDefinition => {
                        snapshot.type_definition(file, offset, &token)
                    }
                };
                let outcome = prepare_outcome(result, &freshness, &token, |target| {
                    let location = target.and_then(|target| {
                        let path = vfs.path(target.file)?;
                        let uri = Uri::from_str(&path.to_uri()?).ok()?;
                        let index = vfs.line_index(target.file)?;
                        Some(Location::new(
                            uri,
                            convert::range(&index, target.range, encoding),
                        ))
                    });
                    match location {
                        Some(location) => PreparedMessage::result(message_id.clone(), location),
                        None => Ok(PreparedMessage::raw_result(
                            message_id.clone(),
                            static_raw("null"),
                        )),
                    }
                });
                TaskOutcome::Navigation {
                    id: task_id.clone(),
                    feature,
                    file,
                    offset,
                    outcome,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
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
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let fallback = self.line_index(file);
        let encoding = self.encoding;
        let format = if self.hover_markdown {
            MarkupKind::Markdown
        } else {
            MarkupKind::PlainText
        };
        let actions_supported = self.hover_actions_supported;
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let started = Instant::now();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.hover(file, offset, &token);
                let mut truncated = false;
                let mut actions = 0usize;
                let outcome = prepare_outcome(result, &freshness, &token, |hover| {
                    let response = hover.and_then(|hover| {
                        let index = vfs.line_index(file).or_else(|| fallback.clone())?;
                        let rendered = convert::render_hover(
                            &hover,
                            &format,
                            &vfs,
                            encoding,
                            actions_supported,
                        );
                        truncated = rendered.truncated;
                        actions = rendered.actions;
                        if rendered.truncated {
                            increment(Counter::HoverTruncations);
                        }
                        Some(LspHover {
                            contents: HoverContents::Markup(MarkupContent {
                                kind: format,
                                value: rendered.value,
                            }),
                            range: Some(convert::range(&index, hover.range, encoding)),
                        })
                    });
                    match response {
                        Some(hover) => PreparedMessage::result(message_id.clone(), hover),
                        None => Ok(PreparedMessage::raw_result(
                            message_id.clone(),
                            static_raw("null"),
                        )),
                    }
                });
                TaskOutcome::Hover {
                    id: task_id.clone(),
                    file,
                    offset,
                    outcome,
                    truncated,
                    actions,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn signature_help_request(&mut self, id: &RequestId, params: Option<Box<RawValue>>) {
        let params: SignatureHelpParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.send_prepared(PreparedMessage::error(id.clone(), error)),
        };
        let Some((file, offset)) = self.position(&params.text_document_position_params) else {
            return self.respond(id.clone(), serde_json::Value::Null);
        };
        self.signature_help_requests += 1;
        if !self.config.signature_help.enable {
            self.signature_help_signatures = 0;
            return self.respond(id.clone(), serde_json::Value::Null);
        }
        let previous = self.selected_signature(&params);
        let token =
            CancellationToken::new().with_deadline(feature_deadline(SIGNATURE_HELP_DEADLINE));
        self.in_flight
            .insert(id.clone(), InFlight::new(file, token.clone()));
        self.spawn_signature_help(id.clone(), file, offset, previous, token, 0);
    }

    /// Returns the label of the signature the client had selected.
    ///
    /// A retrigger carries the previous answer so the tooltip keeps the same
    /// signature while the user types; a client that does not advertise
    /// `contextSupport` never sends it.
    fn selected_signature(&self, params: &SignatureHelpParams) -> Option<String> {
        if !self.signature_client.context_support {
            return None;
        }
        let help = params.context.as_ref()?.active_signature_help.as_ref()?;
        let index = help.active_signature.unwrap_or(0) as usize;
        help.signatures
            .get(index)
            .map(|signature| signature.label.clone())
    }

    fn spawn_signature_help(
        &mut self,
        id: RequestId,
        file: FileId,
        offset: u32,
        previous: Option<String>,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let client = self.signature_client;
        let docs_cache = Arc::clone(&self.signature_docs);
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let started = Instant::now();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.signature_help(file, offset, previous.as_deref(), &token);
                let mut present = false;
                let mut signatures = 0usize;
                let outcome = prepare_outcome(result, &freshness, &token, |help| match help {
                    Some(help) => {
                        present = true;
                        let prepared = crate::signature::prepare_response_with_cache(
                            message_id.clone(),
                            &help,
                            client,
                            stamp,
                            &docs_cache,
                        )?;
                        signatures = prepared.signatures;
                        Ok(prepared.message)
                    }
                    None => Ok(PreparedMessage::raw_result(
                        message_id.clone(),
                        static_raw("null"),
                    )),
                });
                TaskOutcome::SignatureHelp {
                    id: task_id.clone(),
                    file,
                    offset,
                    outcome,
                    present,
                    signatures,
                    previous,
                    stamp,
                    attempts,
                    started,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn spawn_code_actions(
        &mut self,
        id: RequestId,
        file: FileId,
        request: seal_vfs::TextRange,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let encoding = self.encoding;
        let max_per_file = self.config.diagnostics.max_per_file;
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = (|| {
                    let mut diagnostics = snapshot.file_diagnostics(file, &token)?;
                    diagnostics.truncate(max_per_file);
                    Ok(diagnostics)
                })();
                let outcome = prepare_outcome(result, &freshness, &token, |diagnostics| {
                    let actions =
                        convert::code_actions(&vfs, file, request, encoding, &diagnostics);
                    PreparedMessage::result(message_id, actions)
                });
                TaskOutcome::CodeActions {
                    id: task_id.clone(),
                    file,
                    request,
                    outcome,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn spawn_document_diagnostic(
        &mut self,
        id: RequestId,
        file: FileId,
        version: Option<i32>,
        previous: Option<String>,
        token: CancellationToken,
        attempts: u32,
    ) {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let freshness = WorkerFreshness::capture(&self.freshness_epoch);
        let stamp = self.handle_stamp(&handle, file);
        let encoding = self.encoding;
        let max_per_file = self.config.diagnostics.max_per_file;
        let check = self.check_lists.get(&file).cloned();
        let events = self.events.clone();
        let task_id = id.clone();
        let message_id = id.clone();
        let response_id = id.clone();
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let result = snapshot.file_diagnostics(file, &token);
                let outcome = prepare_outcome(result, &freshness, &token, |diagnostics| {
                    let mut converted = Vec::new();
                    let mut truncated = false;
                    for diagnostic in &diagnostics {
                        let converted_diagnostic =
                            diagnostics_protocol::ide_diagnostic(&vfs, file, encoding, diagnostic);
                        truncated |= converted_diagnostic.truncated;
                        if let Some(diagnostic) = converted_diagnostic.diagnostic {
                            converted.push(diagnostic);
                        }
                    }
                    if let Some(check) = check {
                        converted.extend(check.iter().cloned());
                    }
                    let (converted, cap_truncated) =
                        diagnostics_protocol::cap_diagnostics(converted, max_per_file);
                    if truncated || cap_truncated {
                        increment(Counter::DiagnosticTruncations);
                    }
                    diagnostics_protocol::prepare_pull_response(
                        message_id,
                        Some(&stamp),
                        previous.as_deref(),
                        converted,
                    )
                });
                TaskOutcome::PullDiagnostics {
                    id: task_id.clone(),
                    file,
                    version,
                    previous,
                    outcome,
                    stamp,
                    attempts,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Panicked { id: Some(task_id) },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if !self.pool.spawn(Lane::Latency, task) {
            self.in_flight.remove(&response_id);
            self.respond_busy(&response_id);
        }
    }

    fn respond_pull(
        &self,
        id: RequestId,
        stamp: Option<&FreshnessStamp>,
        previous: Option<&str>,
        diagnostics: Vec<LspDiagnostic>,
    ) {
        let digest = diagnostics_protocol::diagnostics_digest(&diagnostics);
        let result_id = stamp.map(|stamp| pull_result_id(stamp, digest));
        let response = match &result_id {
            Some(id) if previous == Some(id.as_str()) => DocumentDiagnosticReportResult::Report(
                DocumentDiagnosticReport::Unchanged(RelatedUnchangedDocumentDiagnosticReport {
                    related_documents: None,
                    unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport {
                        result_id: id.clone(),
                    },
                }),
            ),
            _ => DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(
                RelatedFullDocumentDiagnosticReport {
                    related_documents: None,
                    full_document_diagnostic_report: FullDocumentDiagnosticReport {
                        result_id,
                        items: diagnostics,
                    },
                },
            )),
        };
        self.respond(id, response);
    }

    fn respond_empty_pull(
        &self,
        id: &RequestId,
        stamp: Option<&FreshnessStamp>,
        previous: Option<&str>,
    ) {
        self.respond_pull(id.clone(), stamp, previous, Vec::new());
    }

    /// Renders a navigation target.
    ///
    /// The IDE follows a target in generated code back to the template call or
    /// the caller token it came from, so every navigation feature answers a
    /// location in a real file.
    fn respond_empty_completion(&self, id: &RequestId) {
        self.respond(
            id.clone(),
            CompletionList {
                is_incomplete: false,
                items: Vec::new(),
            },
        );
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
        let cache = self.host.semantic_cache_stats();
        let hints = self.inlay_cache.stats();
        let completions = self.completion_cache.stats();
        let ingress_stats = self.events.stats();
        transport::publish_ingress_gauges(&ingress_stats);
        let outgoing = self.outgoing.stats();
        seal_metrics::set_gauge(
            Gauge::PendingDiagnostics,
            self.pending_diagnostics.len() as u64,
        );
        seal_metrics::set_gauge(
            Gauge::PublishedFiles,
            self.published
                .values()
                .filter(|published| published.frontend.is_some())
                .count() as u64,
        );
        let metrics = seal_metrics::snapshot();
        let stage_names = [
            Stage::Sync,
            Stage::Snapshot,
            Stage::Parse,
            Stage::Header,
            Stage::Body,
            Stage::Lowering,
            Stage::Feature,
            Stage::Conversion,
            Stage::Serialization,
            Stage::QueueWait,
            Stage::LockWait,
            Stage::Checker,
            Stage::CancelObservation,
        ];
        let stages: serde_json::Map<String, serde_json::Value> = stage_names
            .into_iter()
            .map(|stage| {
                let stat = metrics.stage(stage);
                (
                    seal_metrics::stage_name(stage).to_owned(),
                    serde_json::json!({
                        "count": stat.count,
                        "totalNs": stat.total_ns,
                        "maxNs": stat.max_ns,
                        "meanNs": stat.mean_ns(),
                    }),
                )
            })
            .collect();
        let counters: serde_json::Map<String, serde_json::Value> = seal_metrics::ALL_COUNTERS
            .into_iter()
            .map(|counter| {
                (
                    seal_metrics::counter_name(counter).to_owned(),
                    serde_json::json!(metrics.counter(counter)),
                )
            })
            .collect();
        let histograms: serde_json::Map<String, serde_json::Value> = seal_metrics::ALL_HISTOGRAMS
            .into_iter()
            .map(|histogram| {
                let stat = metrics.histogram(histogram);
                (
                    seal_metrics::histogram_name(histogram).to_owned(),
                    serde_json::json!({
                        "count": stat.count,
                        "buckets": stat.buckets,
                        "maxNs": stat.max_ns,
                        "p95Ns": stat.p95_ns(),
                    }),
                )
            })
            .collect();
        let cancellation = serde_json::json!({
            "cancelledRequests": metrics.counter(Counter::CancelledRequests),
            "staleResults": metrics.counter(Counter::StaleResults),
            "droppedResults": metrics.counter(Counter::DroppedResults),
            "deadlineExpirations": metrics.counter(Counter::DeadlineExpirations),
            "serverCancelled": metrics.counter(Counter::ServerCancelled),
            "queueWait": {
                "count": metrics.histogram(Histogram::QueueWait).count,
                "p95Ns": metrics.histogram(Histogram::QueueWait).p95_ns(),
                "maxNs": metrics.histogram(Histogram::QueueWait).max_ns,
            },
            "lockWait": {
                "count": metrics.histogram(Histogram::LockWait).count,
                "p95Ns": metrics.histogram(Histogram::LockWait).p95_ns(),
                "maxNs": metrics.histogram(Histogram::LockWait).max_ns,
            },
            "cancelObservation": {
                "count": metrics.histogram(Histogram::CancelObservation).count,
                "p95Ns": metrics.histogram(Histogram::CancelObservation).p95_ns(),
                "maxNs": metrics.histogram(Histogram::CancelObservation).max_ns,
            },
        });
        let gauge_names = [
            Gauge::QueueLatency,
            Gauge::QueueNormal,
            Gauge::QueueBackground,
            Gauge::PendingDiagnostics,
            Gauge::PublishedFiles,
            Gauge::ActiveTasks,
            Gauge::QueueIngressMessages,
            Gauge::QueueIngressBytes,
            Gauge::QueueOutgoingMessages,
            Gauge::QueueOutgoingBytes,
        ];
        let gauges: serde_json::Map<String, serde_json::Value> = gauge_names
            .into_iter()
            .map(|gauge| {
                (
                    seal_metrics::gauge_name(gauge).to_owned(),
                    serde_json::json!(metrics.gauge(gauge)),
                )
            })
            .collect();
        let mut payload = serde_json::json!({
            "server": "seal-lsp",
            "version": env!("CARGO_PKG_VERSION"),
            "encoding": self.encoding.as_str(),
            "pullDiagnostics": self.pull_diagnostics,
            "refreshSupport": self.refresh_support,
            "revision": self.host.revision(),
            "files": self.host.vfs().file_count(),
            "projectPackages": project_packages,
            "projectFiles": project_files,
            "primaryPackage": primary_package,
            "primaryFiles": primary_files,
            "openDocuments": self.host.vfs().open_document_count(),
            "documents": {
                "tracked": self.documents.active_count(),
                "synced": self.documents.count(DocumentState::Synced),
                "desynchronized": self.documents.count(DocumentState::Desynchronized),
                "rejectedTooLarge": self.documents.count(DocumentState::RejectedTooLarge),
                "overlayBytes": self.documents.total_bytes(),
                "maxDocumentBytes": self.sync_limits.max_document_bytes,
                "maxOpenDocuments": self.sync_limits.max_open_documents,
                "maxTotalOverlayBytes": self.sync_limits.max_total_overlay_bytes,
                "warnings": self.document_warnings,
                "failures": self.document_failures,
                "ignoredUpdates": self.ignored_sync_updates,
                "staleVersions": self.stale_document_versions,
                "desyncTransitions": self.desync_transitions,
                "rejectedTransitions": self.rejected_transitions,
            },
            "roots": roots,
            "pendingDiagnostics": self.pending_diagnostics.len(),
            "publishedFiles": self
                .published
                .values()
                .filter(|published| published.frontend.is_some())
                .count(),
            "sweepRemaining": self.sweep.as_ref().map_or(0, VecDeque::len),
            "views": {
                "installed": self.host.view_count(),
                "loaded": (0..self.host.view_count())
                    .filter(|view| self.host.view_loaded(*view))
                    .count(),
                "released": self.views_released,
                "generations": (0..self.host.view_count())
                    .map(|view| self.host.analysis_stamp(view).view_generation)
                    .collect::<Vec<_>>(),
            },
            "loader": {
                "generation": self.load_generation,
                "loading": self.pending_load_generation.is_some() || self.loader.loading(),
                "pendingGeneration": self.pending_load_generation,
                "queuedReads": self.loader.queued_reads(),
                "requests": self.load_requests,
                "stale": self.stale_loads,
                "installed": self.loads_installed,
                "failures": self.load_failures,
                "warnings": self.last_load_warnings,
                "lastError": self.last_load_error,
            },
            "diagnostics": {
                "enable": self.config.diagnostics.enable,
                "initialSweep": self.config.diagnostics.initial_sweep,
                "maxPerFile": self.config.diagnostics.max_per_file,
            },
            "checker": {
                "mode": self.config.check.mode.as_str(),
                "generation": self.check_generation,
                "running": self.checker.is_some(),
                "files": self.check_lists.len(),
                "lastDurationMs": self.last_check_duration_ms,
                "lastError": self.last_check_error,
            },
            "diagnosticFailures": self.diagnostics_failures,
            "bodyQueries": self.body_queries,
            "bodyDiagnostics": self.body_diagnostics,
            "semanticTokens": {
                "requests": self.token_requests,
                "deltas": self.token_deltas,
                "lastMs": self.last_token_ms,
                "cachedFiles": self.tokens.len(),
                "cachedBytes": self.token_bytes,
            },
            "folding": {
                "requests": self.folding_requests,
                "lastMs": self.last_folding_ms,
            },
            "selection": {
                "requests": self.selection_requests,
                "lastMs": self.last_selection_ms,
            },
            "completion": {
                "enable": self.config.completion.enable,
                "autoImport": self.config.completion.auto_import,
                "snippets": self.config.completion.snippets && self.completion_client.snippets,
                "maxItems": self.config.completion.max_items,
                "resolve": true,
                "requests": self.completion_requests,
                "items": self.completion_items,
                "lastMs": self.last_completion_ms,
                "resolved": self.completion_resolved,
                "cacheHits": completions.hits,
                "cacheEntries": completions.entries,
                "cacheBytes": completions.bytes,
                "incomplete": self.completion_incomplete,
                "coalesced": self.completion_coalesced,
                "autoImports": self.completion_auto_imports,
                "deadlineExpired": self.last_completion_deadline,
            },
            "hover": {
                "requests": self.hover_requests,
                "lastMs": self.last_hover_ms,
                "truncations": self.hover_truncations,
                "actions": self.hover_actions_rendered,
                "actionsSupported": self.hover_actions_supported,
                "markdown": self.hover_markdown,
                "cacheHits": cache.hits,
                "deadlineExpired": self.last_hover_deadline,
            },
            "signatureHelp": {
                "enabled": self.config.signature_help.enable,
                "requests": self.signature_help_requests,
                "signatures": self.signature_help_signatures,
                "lastMs": self.last_signature_help_ms,
                "deadlineExpired": self.last_signature_help_deadline,
                "labelOffsets": self.signature_client.label_offsets,
                "markdown": self.signature_client.markdown,
            },
            "inlayHints": {
                "enabled": self.config.inlay_hints.enable,
                "supported": self.inlay_hint_support,
                "refreshSupport": self.inlay_refresh_support,
                "requests": self.inlay_hint_requests,
                "hints": self.inlay_hint_hints,
                "lastMs": self.last_inlay_hint_ms,
                "cacheHits": hints.hits,
                "staleRetries": self.inlay_stale_retries,
                "notReady": self.inlay_not_ready,
                "refreshRequests": self.inlay_refresh_requests,
                "cachedFiles": hints.files,
                "cachedBytes": hints.bytes,
            },
            "semanticCache": {
                "files": cache.files,
                "packages": cache.packages,
                "values": cache.values,
                "bytes": cache.bytes,
                "hits": cache.hits,
                "misses": cache.misses,
                "builds": cache.builds,
                "joinedFlights": cache.joined_flights,
                "evictions": cache.evictions,
            },
            "watchedFiles": {
                "batches": self.watched_batches,
                "changes": self.watched_changes,
                "reloads": self.watched_reloads,
            },
            "openDocumentsReevaluated": self.open_documents_reevaluated,
            "lastDiagnosticError": self.last_diagnostic_error,
            "cancellation": cancellation,
            "inFlight": self.in_flight.len(),
            "workers": self.pool.worker_count(),
            "uptimeMs": self.started.elapsed().as_millis() as u64,
            "queues": {
                "ingress": {
                    "messages": ingress_stats.iter().map(|lane| lane.messages).sum::<usize>(),
                    "bytes": ingress_stats.iter().map(|lane| lane.bytes).sum::<usize>(),
                    "peakMessages": ingress_stats.iter().map(|lane| lane.peak_messages).sum::<usize>(),
                    "peakBytes": ingress_stats.iter().map(|lane| lane.peak_bytes).sum::<usize>(),
                    "lanes": ingress_stats.iter().map(|lane| serde_json::json!({
                        "messages": lane.messages,
                        "bytes": lane.bytes,
                        "peakMessages": lane.peak_messages,
                        "peakBytes": lane.peak_bytes,
                        "received": lane.received,
                    })).collect::<Vec<_>>(),
                },
                "outgoing": queue_stats_json(outgoing),
            },
        });
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "background".to_owned(),
                serde_json::json!({
                    "headerPassRunning": self.header_pass_running,
                    "runningDiagnostics": self.running_diagnostics.len(),
                    "inFlight": self.in_flight.len(),
                }),
            );
            object.insert(
                "metrics".to_owned(),
                serde_json::json!({
                    "stages": stages,
                    "counters": counters,
                    "gauges": gauges,
                    "histograms": histograms,
                    "traceEnabled": self.metrics_trace,
                    "rssKiB": seal_metrics::process_rss_kb(),
                }),
            );
        }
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
        if self.cancel_deferred(&id) {
            return;
        }
        match self.in_flight.get(&id) {
            Some(entry) => {
                entry.token.cancel();
                increment(Counter::CancelledRequests);
                self.logger.debug(format!("cancelled request {id}"));
            }
            None => {
                self.logger
                    .debug(format!("ignoring cancel for unknown request {id}"));
            }
        }
    }

    fn cancel_all(&mut self) {
        for entry in self.in_flight.values() {
            entry.token.cancel();
        }
    }

    /// Marks every in-flight request stale after a project or view change.
    fn mark_all_stale(&mut self) {
        for entry in self.in_flight.values() {
            entry.token.mark_stale();
        }
        for group in self.completion_groups.values() {
            if let Some(entry) = self.in_flight.get(&group.leader) {
                entry.token.mark_stale();
            }
            for follower in &group.followers {
                follower.token.mark_stale();
            }
        }
        for group in self.inlay_groups.values() {
            group.token.mark_stale();
        }
    }

    /// Returns the current document stamp of a file.
    fn document_stamp(&self, file: FileId) -> DocumentStamp {
        let vfs = self.host.vfs();
        let path = vfs.path(file);
        let entry = path.and_then(|path| self.documents.entry(path));
        let state = entry.map_or(DocumentState::Closed, |entry| entry.state);
        let open_generation = path.map_or(0, |path| self.documents.generation(path));
        match state {
            DocumentState::Synced => {
                let text = vfs.text(file).map(|text| text.as_ref());
                DocumentStamp::new(file, vfs.overlay_version(file), text, open_generation)
            }
            DocumentState::Desynchronized | DocumentState::RejectedTooLarge => DocumentStamp::new(
                file,
                entry.and_then(|entry| entry.version),
                None,
                open_generation,
            ),
            DocumentState::Closed => {
                let text = vfs.text(file).map(|text| text.as_ref()).or_else(|| {
                    self.generated_files
                        .get(&file)
                        .map(|document| document.text.as_ref())
                });
                DocumentStamp::new(file, None, text, open_generation)
            }
        }
    }

    /// Bumps the shared freshness epoch seen by worker pre-gates.
    fn bump_freshness(&self) {
        self.freshness_epoch.fetch_add(1, Ordering::Release);
    }

    /// Returns the current combined stamp of a file in its installed view.
    fn file_stamp(&self, file: FileId) -> FreshnessStamp {
        FreshnessStamp {
            document: self.document_stamp(file),
            analysis: self.host.analysis_stamp(self.host.view_of(file)),
            checker_epoch: self.checker_epoch,
        }
    }

    /// Captures the combined stamp of `file` from a snapshot handle.
    fn handle_stamp(&self, handle: &SnapshotHandle, file: FileId) -> FreshnessStamp {
        FreshnessStamp {
            document: self.document_stamp(file),
            analysis: handle.stamp(),
            checker_epoch: self.checker_epoch,
        }
    }

    /// Returns the current combined stamp for the view and document of `expected`.
    fn current_stamp(&self, expected: FreshnessStamp) -> FreshnessStamp {
        FreshnessStamp {
            document: self.document_stamp(expected.document.file),
            analysis: self.host.analysis_stamp(expected.analysis.view),
            checker_epoch: self.checker_epoch,
        }
    }

    /// Marks that the installed checker diagnostics changed.
    fn bump_checker_epoch(&mut self) {
        self.checker_epoch = self.checker_epoch.wrapping_add(1);
    }

    /// Decides whether a result stamped `expected` still describes the current state.
    fn gate_decision(
        &self,
        expected: FreshnessStamp,
        entry: Option<&InFlight>,
        attempts: u32,
    ) -> GateDecision {
        let current = self.current_stamp(expected);
        let Some(entry) = entry else {
            return FreshnessGate::new(expected, attempts, false, false).decide(&current);
        };
        let cancelled = entry.token.is_requested();
        if entry.token.is_stale() && expected == current {
            return GateDecision::ContentModified;
        }
        let retryable = !entry.token.deadline_expired() && !entry.token.is_requested();
        FreshnessGate::new(expected, attempts, cancelled, retryable).decide(&current)
    }

    /// Reports a document failure to the user once per transition.
    fn warn_document(&mut self, path: &VfsPath, message: &str) {
        self.document_warnings += 1;
        self.notify(
            "window/showMessage",
            ShowMessageParams {
                typ: MessageType::WARNING,
                message: message.to_owned(),
            },
        );
        self.logger.warn(format!("{message} ({path})"));
    }

    /// Drops the analysis state of a document whose overlay is gone or failed.
    fn drop_document_analysis(&mut self, file: FileId) {
        self.open_files.remove(&file);
        self.pending_diagnostics.remove(&file);
        self.running_diagnostics.remove(&file);
        self.cancel_file(file);
        self.remove_tokens(file);
        self.completion_cache.remove_file(file);
        self.inlay_cache.remove(file);
        self.clear_diagnostics(file, None);
    }

    /// Moves a document to a failure state, drops its overlay and analysis,
    /// cancels work for it, and warns the user when the transition is new.
    fn fail_document(
        &mut self,
        path: &VfsPath,
        state: DocumentState,
        version: Option<i32>,
        reason: String,
    ) {
        let transition = self.documents.mark_failed(path.clone(), state, version);
        match state {
            DocumentState::Desynchronized => self.desync_transitions += 1,
            DocumentState::RejectedTooLarge => self.rejected_transitions += 1,
            DocumentState::Closed | DocumentState::Synced => {}
        }
        let file = self.host.vfs().file_id(path);
        if let Some(file) = file {
            if self.host.vfs().is_open(file) {
                let batch = sync::close_batch(path);
                let change = self.host.vfs().apply(&batch);
                self.host.apply_vfs_change(&change);
                self.bump_freshness();
            }
            self.drop_document_analysis(file);
        }
        if transition.notify {
            let message = format!(
                "seal-lsp: {path}: {reason}. Analysis for this document is paused; reopen it or \
                 send a full-text change within the limits."
            );
            self.warn_document(path, &message);
        }
    }

    /// Applies a synchronization failure to the document table.
    fn handle_sync_failure(
        &mut self,
        path: &VfsPath,
        error: sync::SyncError,
        version: Option<i32>,
    ) {
        self.document_failures += 1;
        if error == sync::SyncError::StaleVersion {
            self.stale_document_versions += 1;
        }
        let Some(state) = error.failure_state() else {
            self.logger
                .warn(format!("ignoring document update for {path}: {error}"));
            return;
        };
        if self.documents.state(path) == state && state != DocumentState::Synced {
            self.ignored_sync_updates += 1;
            self.logger
                .debug(format!("ignoring document update for {path}: {error}"));
            return;
        }
        let version = if error == sync::SyncError::StaleVersion {
            None
        } else {
            version
        };
        self.fail_document(path, state, version, error.to_string());
    }

    /// Handles a VFS notification that ignored an overlay update because its
    /// version was not newer than the stored one.
    fn handle_vfs_ignored(&mut self, path: &VfsPath) {
        self.document_failures += 1;
        self.ignored_sync_updates += 1;
        self.stale_document_versions += 1;
        if matches!(
            self.documents.state(path),
            DocumentState::Desynchronized | DocumentState::RejectedTooLarge
        ) {
            return;
        }
        self.fail_document(
            path,
            DocumentState::Desynchronized,
            None,
            "the overlay update was ignored because its version was not newer".to_owned(),
        );
    }

    /// Applies a batch to one document, handling ignored updates.
    fn apply_document_batch(
        &mut self,
        path: &VfsPath,
        batch: seal_vfs::ChangeBatch,
    ) -> Option<VfsChange> {
        let change = self.host.vfs().apply(&batch);
        for changed in &change.changed {
            self.cancel_file(changed.id);
        }
        if !change.ignored.is_empty() {
            let ignored: Vec<VfsPath> = change
                .ignored
                .iter()
                .filter_map(|id| change.vfs.path(*id).cloned())
                .collect();
            if ignored.is_empty() {
                self.handle_vfs_ignored(path);
            } else {
                for ignored_path in ignored {
                    self.handle_vfs_ignored(&ignored_path);
                }
            }
            return None;
        }
        self.host.apply_vfs_change(&change);
        self.bump_freshness();
        Some(change)
    }

    fn did_open(&mut self, params: Option<Box<RawValue>>) {
        let _sync = Timer::start(Stage::Sync);
        let params: DidOpenTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didOpen: {error}")),
        };
        if matches!(
            crate::document::parse(params.text_document.uri.as_str()),
            Some(crate::document::Address::Expansion(_))
        ) {
            // A generated document is read-only and its text is the revision's,
            // so opening it adds nothing to the VFS.
            self.logger.debug(format!(
                "ignoring didOpen for generated {}",
                params.text_document.uri.as_str()
            ));
            return;
        }
        let path = match sync::path_of(params.text_document.uri.as_str()) {
            Ok(path) => path,
            Err(error) => return self.logger.warn(format!("ignoring didOpen: {error}")),
        };
        let version = params.text_document.version;
        let prepared = match sync::prepare_open(
            &self.documents,
            &path,
            &params.text_document.text,
            &self.sync_limits,
        ) {
            Ok(prepared) => prepared,
            Err(error) => return self.handle_sync_failure(&path, error, Some(version)),
        };
        let close_first = self
            .host
            .vfs()
            .file_id(&path)
            .and_then(|file| self.host.vfs().overlay_version(file))
            .is_some_and(|current| version <= current);
        let batch = sync::open_batch(&path, prepared.text, version, close_first);
        let Some(change) = self.apply_document_batch(&path, batch) else {
            return;
        };
        self.documents
            .mark_synced(path.clone(), version, prepared.bytes, true);
        for changed in &change.changed {
            self.open_files.insert(changed.id);
            self.remove_tokens(changed.id);
            self.completion_cache.remove_file(changed.id);
            self.inlay_cache.remove(changed.id);
        }
        // An open document always needs its body analyzed, even when its text
        // still matches the file on disk and the VFS reports no text change.
        let due = Instant::now() + DIAGNOSTIC_DEBOUNCE;
        let mut opened = false;
        for changed in &change.changed {
            if let Some(overlay_version) = self.host.vfs().overlay_version(changed.id) {
                self.schedule_file(changed.id, Some(overlay_version), true, due);
                opened = true;
            }
        }
        if opened {
            self.schedule_header_pass(due);
        }
        self.refresh_project(&path);
        self.logger
            .debug(format!("opened {path} at version {version}"));
    }

    fn did_change(&mut self, params: Option<Box<RawValue>>) {
        let _sync = Timer::start(Stage::Sync);
        let params: DidChangeTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didChange: {error}")),
        };
        if matches!(
            crate::document::parse(params.text_document.uri.as_str()),
            Some(crate::document::Address::Expansion(_))
        ) {
            // The text of a generated document belongs to the revision: an edit
            // to it could not be stored, so it is refused instead of applied.
            self.logger.warn(format!(
                "ignoring didChange for read-only generated {}",
                params.text_document.uri.as_str()
            ));
            return;
        }
        let path = match sync::path_of(params.text_document.uri.as_str()) {
            Ok(path) => path,
            Err(error) => return self.logger.warn(format!("ignoring didChange: {error}")),
        };
        let Some(entry) = self.documents.entry(&path).cloned() else {
            return self
                .logger
                .warn(format!("ignoring didChange for unopened document: {path}"));
        };
        let file_for_text = self.host.vfs().file_id(&path);
        let current_text = file_for_text
            .and_then(|file| self.host.vfs().text(file))
            .cloned();
        let prepared = match sync::prepare_change(
            &self.documents,
            &path,
            &entry,
            current_text.as_ref(),
            &params,
            self.encoding,
            &self.sync_limits,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                return self.handle_sync_failure(&path, error, Some(params.text_document.version));
            }
        };
        let version = params.text_document.version;
        let recovery = entry.state != DocumentState::Synced;
        let batch = sync::change_batch(&path, prepared.text, version);
        let Some(change) = self.apply_document_batch(&path, batch) else {
            return;
        };
        self.documents
            .mark_synced(path.clone(), version, prepared.bytes, recovery);
        if recovery {
            for changed in &change.changed {
                self.open_files.insert(changed.id);
                self.remove_tokens(changed.id);
                self.completion_cache.remove_file(changed.id);
                self.inlay_cache.remove(changed.id);
            }
        }
        if change.changed.iter().any(|changed| changed.text_changed) {
            let was_running = self.checker.is_some();
            self.stop_checker();
            let mut dropped = false;
            for changed in &change.changed {
                if self.check_lists.remove(&changed.id).is_some() {
                    dropped = true;
                    self.publish_union(changed.id);
                }
            }
            if dropped {
                self.bump_checker_epoch();
            }
            if was_running || dropped {
                self.request_diagnostic_refresh();
                self.notify_check_status();
            }
        }
        if recovery {
            let due = Instant::now() + DIAGNOSTIC_DEBOUNCE;
            for changed in &change.changed {
                if self.host.vfs().is_open(changed.id) {
                    self.schedule_file(changed.id, Some(version), true, due);
                }
            }
            self.schedule_header_pass(due);
        } else {
            self.schedule_diagnostics(&change);
        }
    }

    fn did_close(&mut self, params: Option<Box<RawValue>>) {
        let _sync = Timer::start(Stage::Sync);
        let params: DidCloseTextDocumentParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => return self.logger.warn(format!("invalid didClose: {error}")),
        };
        if matches!(
            crate::document::parse(params.text_document.uri.as_str()),
            Some(crate::document::Address::Expansion(_))
        ) {
            self.logger.debug(format!(
                "ignoring didClose for generated {}",
                params.text_document.uri.as_str()
            ));
            return;
        }
        let path = match sync::path_of(params.text_document.uri.as_str()) {
            Ok(path) => path,
            Err(error) => return self.logger.warn(format!("ignoring didClose: {error}")),
        };
        let tracked = self.documents.close(&path).is_some();
        let batch = sync::close_batch(&path);
        let change = self.host.vfs().apply(&batch);
        self.host.apply_vfs_change(&change);
        self.bump_freshness();
        let mut ids: BTreeSet<FileId> = change.changed.iter().map(|changed| changed.id).collect();
        if tracked {
            if let Some(file) = self.host.vfs().file_id(&path) {
                ids.insert(file);
            }
        }
        for file in ids {
            self.drop_document_analysis(file);
            self.maybe_release_view(self.host.view_of(file));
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
        match crate::document::parse(params.text_document.uri.as_str()) {
            Some(crate::document::Address::Real(path)) => {
                self.loader.read_saved(path.clone());
                self.refresh_project(&path);
                self.check_saved(&path);
            }
            Some(crate::document::Address::Expansion(_)) => self.logger.debug(format!(
                "ignoring didSave for generated {}",
                params.text_document.uri.as_str()
            )),
            None => self.logger.warn(format!(
                "ignoring saved document URI: {}",
                params.text_document.uri.as_str()
            )),
        }
    }

    /// Starts the checker for the root that owns a saved source.
    ///
    /// When a saved file is not in the installed model yet and a load is in
    /// flight, the check waits until the new model installs.
    fn check_saved(&mut self, path: &VfsPath) {
        if !self.config.diagnostics.enable || self.config.check.mode == CheckMode::Off {
            self.pending_check = None;
            return;
        }
        let Some((root, package)) = self.checker_root(path) else {
            if self.pending_load_generation.is_some() {
                self.pending_check = Some(path.clone());
            } else if self.pending_check.as_ref() == Some(path) {
                self.pending_check = None;
            }
            return;
        };
        self.pending_check = None;
        if let Err(error) = self.start_checker(root, package) {
            self.last_check_error = Some(error.clone());
            self.logger.warn(error);
            self.notify_check_status();
        }
    }

    /// Returns the root and package that own `path`.
    fn checker_root(&self, path: &VfsPath) -> Option<(VfsPath, usize)> {
        let workspace = self.host.workspace();
        let root = workspace.root_for_path(path)?;
        let file = self.host.vfs().file_id(path)?;
        let package = self.host.project()?.package_of_file(file)?;
        Some((root.path.clone(), package))
    }

    fn start_checker(&mut self, root: VfsPath, package: usize) -> Result<(), String> {
        self.stop_checker();
        let generation = self.check_generation;
        let request = CheckRequest {
            generation,
            root,
            package,
            config: self.config.check.clone(),
        };
        if !self.checker_supervisor.start(request) {
            return Err("the checker supervisor is not running".to_owned());
        }
        self.last_check_error = None;
        Ok(())
    }

    /// Signals the checker actor to stop and invalidates its generation.
    fn stop_checker(&mut self) {
        self.checker = None;
        self.checker_supervisor.stop();
        self.check_generation = self.check_generation.wrapping_add(1);
    }

    /// Signals the checker actor to stop, waits for the bounded deadline, and
    /// reports whether the actor became idle.
    fn stop_checker_wait(&mut self) -> bool {
        let stopped = self
            .checker_supervisor
            .stop_and_wait(self.transport_limits.join_timeout);
        self.checker = None;
        self.check_generation = self.check_generation.wrapping_add(1);
        if !stopped {
            self.actor_failed = true;
            self.last_check_error = Some("the checker did not stop before the deadline".to_owned());
            self.logger
                .error("the checker did not stop before the deadline");
        }
        stopped
    }

    fn checker_started(&mut self, generation: u64) {
        if generation != self.check_generation {
            return;
        }
        self.checker = Some(CheckerRun);
        increment(Counter::CheckerRuns);
        self.notify_check_status();
    }

    fn checker_failed(&mut self, generation: u64, error: String) {
        if generation != self.check_generation {
            return;
        }
        self.checker = None;
        self.last_check_error = Some(error.clone());
        self.logger.warn(error);
        self.notify_check_status();
    }

    #[allow(clippy::too_many_arguments)]
    fn checker_finished(
        &mut self,
        generation: u64,
        root: VfsPath,
        package: usize,
        status: Option<ExitStatus>,
        lines: Vec<String>,
        truncated: bool,
        stderr: String,
        timed_out: bool,
        started: Instant,
    ) {
        if generation != self.check_generation {
            return;
        }
        self.checker = None;
        if timed_out {
            seal_metrics::record_stage(Stage::Checker, started.elapsed());
            let message = format!(
                "checker timed out after {}s",
                self.config.check.timeout.as_secs()
            );
            self.last_check_error = Some(message.clone());
            self.logger.warn(message);
            self.clear_check_lists();
            self.request_diagnostic_refresh();
            self.notify_check_status();
            return;
        }
        let vfs = Arc::clone(self.host.vfs());
        let encoding = self.encoding;
        let max_per_file = self.config.diagnostics.max_per_file;
        let (primary, package_files) = self
            .host
            .project()
            .and_then(|project| project.packages.get(package))
            .map_or_else(
                || (None, BTreeSet::new()),
                |package| {
                    (
                        package.files.first().map(|file| file.file),
                        package.files.iter().map(|file| file.file).collect(),
                    )
                },
            );
        let events = self.events.clone();
        let task = Task::new(move || {
            let result = match panic::catch_unwind(AssertUnwindSafe(|| {
                let parsed = checker::parse(&lines);
                let mut lists: BTreeMap<FileId, Vec<LspDiagnostic>> = BTreeMap::new();
                let mut truncated_diagnostics = 0usize;
                for diagnostic in parsed.diagnostics {
                    let file = if diagnostic.file.is_empty() {
                        let Some(primary) = primary else {
                            continue;
                        };
                        primary
                    } else {
                        if !checker::is_within_root(&diagnostic.file, root.as_str()) {
                            continue;
                        }
                        let Ok(path) = VfsPath::parse(&diagnostic.file) else {
                            continue;
                        };
                        let Some(file) = vfs.file_id(&path) else {
                            continue;
                        };
                        file
                    };
                    if !package_files.contains(&file) {
                        continue;
                    }
                    let converted =
                        diagnostics_protocol::check_diagnostic(&vfs, file, encoding, &diagnostic);
                    truncated_diagnostics += usize::from(converted.truncated);
                    if let Some(converted) = converted.diagnostic {
                        lists.entry(file).or_default().push(converted);
                    }
                }
                for diagnostics in lists.values_mut() {
                    let taken = std::mem::take(diagnostics);
                    let (kept, truncated) =
                        diagnostics_protocol::cap_diagnostics(taken, max_per_file);
                    *diagnostics = kept;
                    truncated_diagnostics += usize::from(truncated);
                }
                CheckerParsedOutcome {
                    lists,
                    truncated_diagnostics,
                    warnings: parsed.warnings,
                    output_truncated: truncated,
                    status,
                    stderr,
                    timed_out: false,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => CheckerParsedOutcome {
                    lists: BTreeMap::new(),
                    truncated_diagnostics: 0,
                    warnings: vec!["the checker parser task panicked".to_owned()],
                    output_truncated: false,
                    status: Some(ExitStatus::default()),
                    stderr: String::new(),
                    timed_out: false,
                },
            };
            let _ =
                events.send_internal(Event::TaskFinished(Box::new(TaskOutcome::CheckerParsed {
                    generation,
                    started,
                    result,
                })));
        });
        if !self.pool.spawn(Lane::Background, task) {
            self.diagnostics_failures += 1;
            self.last_check_error = Some("could not schedule the checker parser".to_owned());
            self.clear_check_lists();
            self.request_diagnostic_refresh();
            self.notify_check_status();
        }
    }

    /// Handles a document-sync notification dropped under ingress pressure.
    fn handle_dropped_sync(&mut self, uri: Option<String>) {
        const REASON: &str = "a document update was dropped because the input queue was full";
        if let Some(uri) = uri {
            if let Ok(path) = sync::path_of(&uri) {
                self.document_failures += 1;
                increment(Counter::SyncFailures);
                self.fail_document(
                    &path,
                    DocumentState::Desynchronized,
                    None,
                    REASON.to_owned(),
                );
                return;
            }
            self.logger.warn(format!(
                "could not extract a document path from dropped sync URI `{uri}`"
            ));
        }
        let paths: Vec<VfsPath> = self
            .open_files
            .iter()
            .filter_map(|file| self.host.vfs().path(*file).cloned())
            .collect();
        if paths.is_empty() {
            self.document_failures += 1;
            increment(Counter::SyncFailures);
            self.document_warnings += 1;
            let message = format!("seal-lsp: {REASON}; analysis is paused for open documents.");
            self.notify(
                "window/showMessage",
                ShowMessageParams {
                    typ: MessageType::WARNING,
                    message: message.clone(),
                },
            );
            self.logger.warn(message);
            return;
        }
        for path in paths {
            self.document_failures += 1;
            increment(Counter::SyncFailures);
            self.fail_document(
                &path,
                DocumentState::Desynchronized,
                None,
                REASON.to_owned(),
            );
        }
    }

    /// Asks a pull-capable client to request diagnostics again.
    ///
    /// A pull client refreshes a document only when it pulls, and the pull it
    /// issues right after a save can finish before the checker does. Without
    /// this request the check result would wait for an unrelated pull, such as
    /// a focus change or opening a settings page.
    fn request_diagnostic_refresh(&mut self) {
        if !self.pull_diagnostics || !self.refresh_support {
            return;
        }
        self.next_server_request = self.next_server_request.wrapping_add(1);
        let id = RequestId::String(format!("seal/refresh/{}", self.next_server_request));
        if !self
            .serializer
            .request(id, "workspace/diagnostic/refresh", serde_json::Value::Null)
        {
            increment(Counter::DroppedNotifications);
            self.logger
                .debug("dropping a diagnostic refresh because the serialization queue is full");
        }
    }

    /// Asks a refresh-capable client to request inlay hints again.
    fn request_inlay_refresh(&mut self) {
        if !self.inlay_hint_support {
            return;
        }
        if !self.inlay_refresh_support {
            if !self.inlay_refresh_warned {
                self.inlay_refresh_warned = true;
                self.logger.info(
                    "the client does not support workspace/inlayHint/refresh; hints update on \
                     the next request",
                );
            }
            return;
        }
        self.next_server_request = self.next_server_request.wrapping_add(1);
        let id = RequestId::String(format!("seal/inlay-refresh/{}", self.next_server_request));
        if self
            .serializer
            .request(id, "workspace/inlayHint/refresh", serde_json::Value::Null)
        {
            self.inlay_refresh_requests += 1;
        } else {
            increment(Counter::DroppedNotifications);
            self.logger
                .debug("dropping an inlay refresh because the serialization queue is full");
        }
    }

    /// Coalesces a refresh after a not-ready result, once per settled revision.
    fn schedule_inlay_refresh(&mut self) {
        if !self.inlay_hint_support || !self.inlay_refresh_support {
            if self.inlay_hint_support && !self.inlay_refresh_warned {
                self.inlay_refresh_warned = true;
                self.logger.info(
                    "the client does not support workspace/inlayHint/refresh; hints update on \
                     the next request",
                );
            }
            return;
        }
        let revision = self.host.revision();
        if self.inlay_failure_refresh == Some(revision) {
            return;
        }
        let due = Instant::now() + INLAY_REFRESH_DELAY;
        match self.inlay_refresh_due.as_mut() {
            Some(pending) => {
                pending.due = pending.due.min(due);
                pending.revision = revision;
            }
            None => {
                self.inlay_refresh_due = Some(InlayRefresh { due, revision });
            }
        }
    }

    /// Sends a scheduled refresh once its revision has settled.
    fn run_due_inlay_refresh(&mut self) {
        let Some(pending) = self.inlay_refresh_due.as_ref() else {
            return;
        };
        let now = Instant::now();
        if pending.due > now {
            return;
        }
        let revision = pending.revision;
        self.inlay_refresh_due = None;
        if revision != self.host.revision() {
            // Analysis is still moving; wait for the new state to settle so the
            // client re-requests once instead of once per edit.
            self.inlay_refresh_due = Some(InlayRefresh {
                due: now + INLAY_REFRESH_DELAY,
                revision: self.host.revision(),
            });
            return;
        }
        if self.inlay_failure_refresh == Some(revision) {
            return;
        }
        self.inlay_failure_refresh = Some(revision);
        self.request_inlay_refresh();
    }

    /// Drops the hint cache and abandons every running group.
    fn clear_inlay_hints(&mut self) {
        for group in self.inlay_groups.values() {
            group.token.cancel();
        }
        self.inlay_groups.clear();
        self.inlay_cache.clear();
        self.inlay_refresh_due = None;
    }

    /// Pushes the current on-save checker state to the client.
    fn notify_check_status(&self) {
        let diagnostics: usize = self.check_lists.values().map(|list| list.len()).sum();
        self.notify(
            "seal/checkStatus",
            CheckStatus {
                running: self.checker.is_some(),
                mode: self.config.check.mode.as_str(),
                files: self.check_lists.len(),
                diagnostics,
                last_duration_ms: self.last_check_duration_ms,
                last_error: self.last_check_error.clone(),
            },
        );
    }

    fn clear_check_lists(&mut self) {
        let files: Vec<FileId> = self.check_lists.keys().copied().collect();
        self.check_lists.clear();
        if !files.is_empty() {
            self.bump_checker_epoch();
        }
        for file in files {
            self.publish_union(file);
        }
    }

    /// Applies client-reported disk changes.
    ///
    /// An open overlay still wins over the disk state. A created, deleted, or
    /// manifest path reloads the model once for the whole notification; a
    /// content-only change of a model file only schedules diagnostics.
    fn did_change_watched_files(&mut self, params: Option<Box<RawValue>>) {
        let params: DidChangeWatchedFilesParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => {
                return self
                    .logger
                    .warn(format!("invalid didChangeWatchedFiles: {error}"));
            }
        };
        self.watched_batches += 1;
        let workspace = self.host.workspace().clone();
        let mut read_paths = Vec::new();
        let mut reload = false;
        for event in params.changes {
            let path = match VfsPath::from_uri(event.uri.as_str()) {
                Ok(path) => path,
                Err(error) => {
                    self.logger.debug(format!("ignoring watched URI: {error}"));
                    continue;
                }
            };
            if !workspace.contains(&path) {
                continue;
            }
            let Some(name) = path.file_name() else {
                continue;
            };
            if name == "seal.toml" {
                self.watched_changes += 1;
                reload = true;
                continue;
            }
            if !name.ends_with(".sl") {
                continue;
            }
            self.watched_changes += 1;
            if event.typ == FileChangeType::CREATED || event.typ == FileChangeType::DELETED {
                reload = true;
            }
            read_paths.push(path);
        }

        if !read_paths.is_empty() {
            self.watched_batch_counter = self.watched_batch_counter.wrapping_add(1);
            if !self
                .loader
                .read_files(self.watched_batch_counter, read_paths)
            {
                self.logger
                    .warn("the loader is not running; dropped watched reads");
            }
        }
        if reload {
            self.watched_reloads += 1;
            self.start_load(&workspace);
            self.notify_check_status();
        }
    }

    /// Applies one batch of disk reads and schedules diagnostics for it.
    fn apply_file_batch(&mut self, batch: ChangeBatch) {
        if batch.is_empty() {
            return;
        }
        let change = self.host.vfs().apply(&batch);
        let before = self.host.revision();
        self.host.apply_vfs_change(&change);
        if self.host.revision() == before {
            return;
        }
        self.bump_freshness();
        let model_changed = change.changed.iter().any(|changed| {
            changed.text_changed
                && self
                    .host
                    .project()
                    .is_some_and(|project| project.package_of_file(changed.id).is_some())
        });
        if !self.config.diagnostics.enable || self.pull_diagnostics {
            if model_changed {
                self.request_diagnostic_refresh();
            }
            return;
        }
        let due = Instant::now() + DIAGNOSTIC_DEBOUNCE;
        for changed in &change.changed {
            if !changed.text_changed {
                continue;
            }
            let model = self
                .host
                .project()
                .is_some_and(|project| project.package_of_file(changed.id).is_some());
            if !model {
                continue;
            }
            match &changed.text {
                Some(_) => {
                    let version = self.host.vfs().overlay_version(changed.id);
                    self.schedule_file(changed.id, version, version.is_some(), due);
                    self.schedule_header_pass(due);
                }
                None => {
                    self.pending_diagnostics.remove(&changed.id);
                    self.clear_diagnostics(changed.id, None);
                    self.published.remove(&changed.id);
                }
            }
        }
        if model_changed {
            self.reevaluate_open_documents(due);
            self.request_diagnostic_refresh();
        }
    }

    fn watched_files_read(&mut self, batch_id: u64, batch: ChangeBatch) {
        if self.logger.enabled(crate::logging::Level::Debug) {
            self.logger
                .debug(format!("watched read batch {batch_id} finished"));
        }
        self.apply_file_batch(batch);
    }

    fn save_read(&mut self, path: &VfsPath, state: Option<FileState>) {
        let Some(state) = state else {
            return;
        };
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetFile {
            path: path.clone(),
            state,
        });
        self.apply_file_batch(batch);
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
        self.host.set_workspace(workspace.clone());
        self.start_load(&workspace);
        self.notify_check_status();
    }

    /// Forces discovery to run again and answers the new counts once installed.
    fn reload_project(&mut self, id: &RequestId) {
        let workspace = self.host.workspace().clone();
        self.reload_waiters.push(id.clone());
        self.start_load(&workspace);
        self.notify_check_status();
    }

    /// Starts one loader generation, replacing any pending older load.
    fn start_load(&mut self, workspace: &Workspace) {
        let generation = self.load_generation.wrapping_add(1);
        self.load_generation = generation;
        if self.pending_load_generation.replace(generation).is_some() {
            self.stale_loads += 1;
        }
        self.load_requests += 1;
        if !self.loader.load(generation, workspace.clone()) {
            self.pending_load_generation = None;
            self.fail_load("the loader is not running".to_owned());
        }
    }

    /// Installs a finished loader result when its generation is still current.
    fn project_loaded(&mut self, generation: u64, result: Result<project::Prepared, String>) {
        if generation != self.load_generation {
            self.stale_loads += 1;
            if self.logger.enabled(crate::logging::Level::Debug) {
                self.logger.debug(format!(
                    "discarding stale project load generation {generation}"
                ));
            }
            return;
        }
        self.pending_load_generation = None;
        match result {
            Ok(prepared) => {
                let before = self.model_files();
                self.clear_tokens();
                self.inlay_cache.clear();
                self.completion_cache.clear();
                let installed = project::install_prepared(&mut self.host, prepared);
                match installed {
                    Ok(installed) => {
                        self.loads_installed += 1;
                        self.last_load_error = None;
                        self.last_load_warnings = installed.warnings.len();
                        let root_state = if installed.warnings.is_empty() {
                            RootState::Ready
                        } else {
                            RootState::Degraded {
                                message: installed.warnings.join("; "),
                            }
                        };
                        self.host.set_root_state(root_state);
                        for warning in &installed.warnings {
                            self.logger.warn(warning.clone());
                        }
                        self.logger.info(format!(
                            "installed {} package(s) with {} source file(s) from {} root(s)",
                            installed.packages,
                            installed.files,
                            self.host.workspace().len()
                        ));
                        let after = self.model_files();
                        let dropped: Vec<FileId> = before.difference(&after).copied().collect();
                        self.drop_closed_files(&dropped);
                        self.mark_all_stale();
                        self.bump_freshness();
                        if self.initialized {
                            self.restart_diagnostics();
                            self.request_inlay_refresh();
                        }
                        self.notify_check_status();
                        let payload = serde_json::json!({
                            "packages": installed.packages,
                            "files": installed.files,
                        });
                        for id in std::mem::take(&mut self.reload_waiters) {
                            self.respond(id, payload.clone());
                        }
                        if let Some(path) = self.pending_check.take() {
                            self.check_saved(&path);
                        }
                        self.replay_deferred();
                    }
                    Err(error) => self.fail_load(format!("project model rejected: {error}")),
                }
            }
            Err(error) => self.fail_load(error),
        }
    }

    /// Records a failed load and answers the requests waiting on it.
    fn fail_load(&mut self, error: String) {
        self.load_failures += 1;
        self.last_load_error = Some(error.clone());
        let root_state = if self.host.project().is_some() {
            RootState::Degraded {
                message: error.clone(),
            }
        } else {
            RootState::Failed {
                message: error.clone(),
            }
        };
        self.host.set_root_state(root_state);
        self.logger.warn(error.clone());
        self.notify_check_status();
        for id in std::mem::take(&mut self.reload_waiters) {
            self.respond_error(&id, error_codes::REQUEST_FAILED, error.clone());
        }
        for request in std::mem::take(&mut self.deferred_requests) {
            self.respond_error(&request.id, error_codes::REQUEST_FAILED, error.clone());
        }
    }

    /// Replays requests that waited for the first project to install.
    fn replay_deferred(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_requests);
        for request in deferred {
            if self.lifecycle != Lifecycle::Running {
                self.respond_error(
                    &request.id,
                    error_codes::REQUEST_CANCELLED,
                    "request cancelled",
                );
                continue;
            }
            self.handle_request(&request.id, &request.method, request.params);
        }
    }

    /// Removes the in-flight entry of a finished task.
    ///
    /// A task whose entry is gone is a late outcome: its request was already
    /// answered or dropped. Counting it keeps exactly-once responsiveness
    /// observable without sending a second response.
    fn take_in_flight(&mut self, id: &RequestId) -> Option<InFlight> {
        let entry = self.in_flight.remove(id);
        if entry.is_none() {
            increment(Counter::DroppedResults);
        }
        entry
    }

    /// Cancels one deferred request, answering it with the cancellation code.
    fn cancel_deferred(&mut self, id: &RequestId) -> bool {
        let Some(position) = self
            .deferred_requests
            .iter()
            .position(|request| &request.id == id)
        else {
            return false;
        };
        self.deferred_requests.remove(position);
        increment(Counter::CancelledRequests);
        self.respond_error(id, error_codes::REQUEST_CANCELLED, "request cancelled");
        true
    }

    /// Returns every file the installed views name.
    fn model_files(&self) -> BTreeSet<FileId> {
        self.host.project_files()
    }

    /// Drops the state of files that left the model, keeping open buffers.
    fn drop_closed_files(&mut self, files: &[FileId]) {
        for file in files {
            if self.host.vfs().is_open(*file) {
                continue;
            }
            self.pending_diagnostics.remove(file);
            self.running_diagnostics.remove(file);
            self.cancel_file(*file);
            self.remove_tokens(*file);
            self.clear_diagnostics(*file, None);
            self.published.remove(file);
        }
    }

    /// Marks the requests that name one file stale.
    fn cancel_file(&mut self, file: FileId) {
        for entry in self.in_flight.values() {
            if entry.file == file {
                entry.token.mark_stale();
            }
        }
        if let Some(group) = self.inlay_groups.get(&file) {
            group.token.mark_stale();
        }
    }

    /// Reloads the project when `path` is a source the model does not know yet.
    ///
    /// A file created during the session is absent from the model until it is
    /// saved, so a save is what brings it in. Opening a file that already lives
    /// on disk but was created after initialization also refreshes the model.
    fn refresh_project(&mut self, path: &VfsPath) {
        let workspace = self.host.workspace().clone();
        if !workspace.contains(path) {
            return;
        }
        if let Some(file) = self.host.vfs().file_id(path) {
            if self.host.view_containing(file).is_some() {
                return;
            }
        }
        self.start_load(&workspace);
    }

    fn schedule_diagnostics(&mut self, change: &VfsChange) {
        if !self.config.diagnostics.enable || self.pull_diagnostics {
            return;
        }
        let now = Instant::now();
        let due = now + DIAGNOSTIC_DEBOUNCE;
        let mut text_changed = false;
        for changed in &change.changed {
            if !changed.text_changed {
                continue;
            }
            text_changed = true;
            match &changed.text {
                Some(_) => {
                    let version = self.host.vfs().overlay_version(changed.id);
                    self.schedule_file(changed.id, version, version.is_some(), due);
                    self.schedule_header_pass(due);
                }
                None => {
                    self.pending_diagnostics.remove(&changed.id);
                    self.clear_diagnostics(changed.id, None);
                    self.published.remove(&changed.id);
                }
            }
        }
        if text_changed {
            self.reevaluate_open_documents(due);
        }
    }

    /// Re-runs the full aggregate for every open project document.
    ///
    /// A signature edit in one file can change the body diagnostics of another,
    /// so every open document is refreshed on a revision. Closed files are not
    /// rechecked; their bodies are out of scope until they are opened again.
    fn reevaluate_open_documents(&mut self, due: Instant) {
        let open: Vec<(FileId, Option<i32>)> = self
            .open_files
            .iter()
            .map(|file| (*file, self.host.vfs().overlay_version(*file)))
            .filter(|(_, version)| version.is_some())
            .collect();
        self.open_documents_reevaluated = open.len();
        for (file, version) in open {
            self.schedule_file(file, version, true, due);
        }
    }

    /// Schedules or merges a diagnostics request for one file.
    fn schedule_file(&mut self, file: FileId, version: Option<i32>, full: bool, due: Instant) {
        if !self.config.diagnostics.enable || self.pull_diagnostics {
            return;
        }
        match self.pending_diagnostics.get_mut(&file) {
            Some(pending) => {
                pending.due = pending.due.min(due);
                pending.version = version;
                pending.full |= full;
            }
            None => {
                self.pending_diagnostics
                    .insert(file, PendingDiagnostics { due, version, full });
            }
        }
    }

    fn schedule_due_diagnostics(&mut self) {
        let now = Instant::now();
        let due: Vec<FileId> = self
            .pending_diagnostics
            .iter()
            .filter(|(file, pending)| {
                pending.due <= now && !self.running_diagnostics.contains_key(file)
            })
            .map(|(file, _)| *file)
            .collect();
        for file in due {
            let Some(pending) = self.pending_diagnostics.remove(&file) else {
                continue;
            };
            self.spawn_diagnostics(file, pending.version, pending.full);
        }
    }

    fn maybe_spawn_pending(&mut self, file: FileId) {
        if self.running_diagnostics.contains_key(&file) {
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
            self.spawn_diagnostics(file, pending.version, pending.full);
        }
    }

    /// Spawns a diagnostics task and reports whether the pool accepted it.
    fn spawn_diagnostics(&mut self, file: FileId, version: Option<i32>, full: bool) -> bool {
        let handle = self.snapshot_handle(file);
        let vfs = Arc::clone(handle.vfs());
        let encoding = self.encoding;
        let max_per_file = self.config.diagnostics.max_per_file;
        let stamp = self.handle_stamp(&handle, file);
        let generation = self.generation;
        let token = CancellationToken::new().with_deadline(feature_deadline(DIAGNOSTIC_DEADLINE));
        let events = self.events.clone();
        self.running_diagnostics.insert(file, generation);
        let task = Task::new(move || {
            let outcome = match panic::catch_unwind(AssertUnwindSafe(|| {
                let snapshot = handle.snapshot();
                let (result, body, header) = if full {
                    let result = snapshot.file_diagnostics(file, &token);
                    let body = snapshot
                        .body_diagnostics(file, &token)
                        .ok()
                        .map(|diagnostics| diagnostics.len());
                    let header = snapshot.file_header_diagnostics(file, &token).ok();
                    (result, body, header)
                } else {
                    let result = snapshot.syntax_header_diagnostics(file, &token);
                    let header = snapshot.header_diagnostics(file, &token).ok();
                    (result, None, header)
                };
                let (result, digest) = match result {
                    Ok(diagnostics) => match token.guard(|| {
                        let mut converted = Vec::new();
                        let mut truncated = false;
                        for diagnostic in &diagnostics {
                            seal_cancel::checkpoint();
                            let converted_diagnostic = diagnostics_protocol::ide_diagnostic(
                                &vfs, file, encoding, diagnostic,
                            );
                            truncated |= converted_diagnostic.truncated;
                            if let Some(diagnostic) = converted_diagnostic.diagnostic {
                                converted.push(diagnostic);
                            }
                        }
                        let (converted, cap_truncated) =
                            diagnostics_protocol::cap_diagnostics(converted, max_per_file);
                        if truncated || cap_truncated {
                            increment(Counter::DiagnosticTruncations);
                        }
                        let digest = diagnostics_protocol::diagnostics_digest(&converted);
                        (Ok(converted), digest)
                    }) {
                        Ok(pair) => pair,
                        Err(reason) => (Err(reason), 0),
                    },
                    Err(reason) => (Err(reason), 0),
                };
                TaskOutcome::Diagnostics {
                    file,
                    version,
                    stamp,
                    generation,
                    header,
                    body,
                    full,
                    result,
                    digest,
                }
            })) {
                Ok(outcome) => outcome,
                Err(_) => TaskOutcome::Diagnostics {
                    file,
                    version,
                    stamp,
                    generation,
                    header: None,
                    body: None,
                    full,
                    result: Err(Cancelled::Requested),
                    digest: 0,
                },
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(outcome)));
        });
        if self.pool.spawn(Lane::Background, task) {
            return true;
        }
        self.running_diagnostics.remove(&file);
        self.schedule_file(
            file,
            version,
            full,
            Instant::now() + Duration::from_millis(50),
        );
        false
    }

    /// Applies a settings change without restarting if nothing changed.
    fn change_configuration(&mut self, params: Option<Box<RawValue>>) {
        let params: DidChangeConfigurationParams = match parse_params(params) {
            Ok(params) => params,
            Err(error) => {
                return self
                    .logger
                    .warn(format!("invalid didChangeConfiguration: {error}"));
            }
        };
        let previous = self.config.clone();
        for warning in self.config.apply_settings(&params.settings) {
            self.logger.warn(warning);
        }
        if previous == self.config {
            return;
        }
        // The options are part of every cache key, but a client change can
        // still alter presentation; dropping the results keeps both sides in
        // step without relying on the key alone.
        self.mark_all_stale();
        self.completion_cache.clear();
        if previous.diagnostics != self.config.diagnostics {
            if !self.config.diagnostics.enable {
                self.generation = self.generation.wrapping_add(1);
                self.pending_diagnostics.clear();
                self.sweep = None;
                self.header_pass_due = None;
                self.header_pass_running = false;
                self.header_pass_views.clear();
                self.header_pass_active = None;
                self.clear_published();
            } else if self.initialized {
                self.restart_diagnostics();
            }
        }
        if previous.inlay_hints != self.config.inlay_hints && self.initialized {
            // The cache stores unfiltered facts, so only the client's view
            // changes; ask it to re-request with the installed settings.
            self.request_inlay_refresh();
        }
        self.notify_check_status();
    }

    /// Clears every published list and rebuilds the diagnostics work queue.
    fn restart_diagnostics(&mut self) {
        if !self.initialized || !self.config.diagnostics.enable {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.pending_diagnostics.clear();
        self.running_diagnostics.clear();
        self.sweep = None;
        self.header_pass_due = None;
        self.header_pass_running = false;
        self.header_pass_views.clear();
        self.header_pass_active = None;
        self.clear_published();
        self.start_sweep();
    }

    /// Queues the initial syntax/header pass.
    ///
    /// Open documents go first and run the full phase-1 aggregate. Closed
    /// project files run the syntax/header-only pass, which does not need the
    /// bodies. Without the initial sweep, only open documents are processed.
    fn start_sweep(&mut self) {
        if self.pull_diagnostics {
            self.sweep = None;
            return;
        }
        let mut files: BTreeSet<FileId> = self.project_files().into_iter().collect();
        files.extend(self.open_files.iter().copied());
        let mut open = Vec::new();
        let mut closed = Vec::new();
        for file in files {
            let version = self.host.vfs().overlay_version(file);
            if version.is_some() {
                open.push(file);
            } else {
                closed.push(file);
            }
        }
        if !self.config.diagnostics.initial_sweep {
            let now = Instant::now();
            for file in &open {
                let version = self.host.vfs().overlay_version(*file);
                self.schedule_file(*file, version, true, now);
            }
            self.sweep = None;
            return;
        }
        let mut queue = VecDeque::new();
        for file in open {
            queue.push_back((file, true));
        }
        for file in closed {
            queue.push_back((file, false));
        }
        self.sweep = Some(queue);
        self.pump_sweep();
    }

    /// Spawns sweep work while the background lane has room.
    fn pump_sweep(&mut self) {
        if !self.config.diagnostics.enable {
            self.sweep = None;
            return;
        }
        loop {
            if self.running_diagnostics.len() >= MAX_DIAGNOSTIC_TASKS {
                return;
            }
            let Some(queue) = self.sweep.as_mut() else {
                return;
            };
            let Some((file, full)) = queue.pop_front() else {
                self.sweep = None;
                return;
            };
            if self.running_diagnostics.contains_key(&file)
                || self.pending_diagnostics.contains_key(&file)
            {
                continue;
            }
            let version = self.host.vfs().overlay_version(file);
            if !self.spawn_diagnostics(file, version, full) {
                return;
            }
        }
    }

    /// Every project file that belongs to the workspace, de-duplicated.
    fn project_files(&self) -> Vec<FileId> {
        let vfs = self.host.vfs();
        let workspace = self.host.workspace();
        self.host
            .project_files()
            .into_iter()
            .filter(|file| vfs.path(*file).is_some_and(|path| workspace.contains(path)))
            .collect()
    }

    /// Queues a header pass for push-diagnostics clients.
    ///
    /// Pull-diagnostics clients request a file's diagnostics directly; running
    /// the workspace header pass for them would materialize every analysis
    /// view for results that are never published.
    fn schedule_header_pass(&mut self, due: Instant) {
        if !self.config.diagnostics.enable || self.pull_diagnostics {
            return;
        }
        self.header_pass_due = Some(due);
    }

    /// Runs the header pass when its debounce elapsed.
    fn maybe_spawn_header_pass(&mut self) {
        if !self.config.diagnostics.enable
            || !self.initialized
            || self.pull_diagnostics
            || self.header_pass_running
        {
            return;
        }
        if !self.header_pass_views.is_empty() {
            // The pool refused a turn; resume the pass where it stopped.
            self.spawn_next_header_view();
            return;
        }
        let Some(due) = self.header_pass_due else {
            return;
        };
        if due > Instant::now() {
            return;
        }
        self.header_pass_due = None;
        self.spawn_header_pass();
    }

    /// Queues the header diagnostics of every project file, grouped by view.
    ///
    /// One view is checked at a time: a workspace can declare dozens of test
    /// targets, and holding a snapshot of every view at once would pay the whole
    /// project's analysis per target simultaneously. A view is released after
    /// its turn when no document of it is open.
    fn spawn_header_pass(&mut self) {
        let mut grouped: BTreeMap<usize, Vec<FileId>> = BTreeMap::new();
        for file in self.project_files() {
            grouped
                .entry(self.host.view_of(file))
                .or_default()
                .push(file);
        }
        self.header_pass_views = grouped.into_iter().collect();
        self.spawn_next_header_view();
    }

    /// Starts the header task of the next view in the queue.
    fn spawn_next_header_view(&mut self) {
        if !self.config.diagnostics.enable || !self.initialized {
            self.header_pass_views.clear();
            self.header_pass_running = false;
            self.header_pass_active = None;
            return;
        }
        while let Some((view, files)) = self.header_pass_views.pop_front() {
            if files.is_empty() {
                continue;
            }
            let handle = self.snapshot_view_handle(view);
            let stamp = handle.stamp();
            let generation = self.generation;
            let token =
                CancellationToken::new().with_deadline(feature_deadline(DIAGNOSTIC_DEADLINE));
            let events = self.events.clone();
            self.header_pass_running = true;
            self.header_pass_active = Some(view);
            let task = Task::new(move || {
                let result = match panic::catch_unwind(AssertUnwindSafe(|| {
                    let snapshot = handle.snapshot();
                    let mut headers = Vec::with_capacity(files.len());
                    for file in files {
                        token.check()?;
                        headers.push((file, snapshot.header_diagnostics(file, &token)?));
                    }
                    Ok::<_, Cancelled>(headers)
                })) {
                    Ok(result) => result,
                    Err(_) => Err(Cancelled::Requested),
                };
                let _ =
                    events.send_internal(Event::TaskFinished(Box::new(TaskOutcome::HeaderPass {
                        stamp,
                        generation,
                        view,
                        result,
                    })));
            });
            if self.pool.spawn(Lane::Background, task) {
                return;
            }
            self.header_pass_running = false;
            self.header_pass_active = None;
            self.header_pass_due = Some(Instant::now() + Duration::from_millis(50));
            return;
        }
        self.header_pass_running = false;
        self.header_pass_active = None;
    }

    /// Releases a view's database when nothing needs it anymore.
    ///
    /// A view stays materialized while a document of it is open, while a task
    /// for it is queued or running, while its header pass or sweep turn is
    /// pending, and while a request for one of its files is in flight. The base
    /// view is never released, and releasing is a no-op when the view is already
    /// idle.
    fn maybe_release_view(&mut self, view: usize) {
        self.release_view_when_idle(view, false);
    }

    /// Returns the pull-diagnostics budget for `file`: a cold target view gets
    /// the longer materialization budget, a warm view the normal one.
    fn pull_diagnostic_deadline(&self, file: FileId) -> Duration {
        let view = self.host.view_of(file);
        if self.host.view_loaded(view) {
            feature_deadline(PULL_DIAGNOSTIC_DEADLINE)
        } else {
            feature_deadline(PULL_DIAGNOSTIC_COLD_DEADLINE)
        }
    }

    /// Returns a snapshot handle for `file` after making room for its view.
    fn snapshot_handle(&mut self, file: FileId) -> SnapshotHandle {
        self.ensure_view_capacity(self.host.view_of(file));
        self.host.snapshot_handle(file)
    }

    /// Returns a whole-view snapshot handle after making room for its view.
    fn snapshot_view_handle(&mut self, view: usize) -> SnapshotHandle {
        self.ensure_view_capacity(view);
        self.host.snapshot_view_handle(view)
    }

    /// Evicts the least recently used idle target view before a new target view
    /// materializes, so two large target views do not coexist needlessly.
    fn ensure_view_capacity(&mut self, view: usize) {
        if view == 0 || self.host.view_loaded(view) {
            return;
        }
        let target_loaded = (1..self.host.view_count())
            .filter(|candidate| self.host.view_loaded(*candidate))
            .count();
        if target_loaded < MAX_LOADED_TARGET_VIEWS {
            return;
        }
        for candidate in self.host.loaded_views_by_recency() {
            if candidate == 0 || candidate == view {
                continue;
            }
            if self.release_view_when_idle(candidate, true) {
                return;
            }
        }
    }

    /// Releases an idle target view when more than the retention budget is loaded.
    fn enforce_view_budget(&mut self) {
        let limit = 1 + MAX_LOADED_TARGET_VIEWS;
        let mut loaded = (0..self.host.view_count())
            .filter(|view| self.host.view_loaded(*view))
            .count();
        if loaded <= limit {
            return;
        }
        for view in self.host.loaded_views_by_recency() {
            if loaded <= limit {
                break;
            }
            if view == 0 || !self.host.view_loaded(view) {
                continue;
            }
            if self.release_view_when_idle(view, true) {
                loaded -= 1;
            }
        }
    }

    /// Releases one target view if no active work owns it.
    ///
    /// When `allow_open` is false, an open document routed to the view also
    /// keeps it loaded. The budget path passes true because a released view is
    /// rematerialized on demand from the current VFS snapshot; this bounds
    /// memory when many test targets have open documents.
    fn release_view_when_idle(&mut self, view: usize, allow_open: bool) -> bool {
        if view == 0 || self.header_pass_active == Some(view) {
            return false;
        }
        if self
            .header_pass_views
            .iter()
            .any(|(queued, _)| *queued == view)
        {
            return false;
        }
        // Only files whose requests route to this view keep it loaded. A
        // shared dependency file also appears in every target view's package
        // list, but its requests use the view that owns the file; treating it
        // as a member of every view would pin every target view forever.
        if !allow_open
            && self
                .open_files
                .iter()
                .any(|file| self.host.view_of(*file) == view)
        {
            return false;
        }
        if self.sweep.as_ref().is_some_and(|queue| {
            queue
                .iter()
                .any(|(file, _)| self.host.view_of(*file) == view)
        }) {
            return false;
        }
        if self
            .pending_diagnostics
            .keys()
            .chain(self.running_diagnostics.keys())
            .any(|file| self.host.view_of(*file) == view)
        {
            return false;
        }
        if self
            .in_flight
            .values()
            .any(|entry| self.host.view_of(entry.file) == view)
        {
            return false;
        }
        if self
            .inlay_groups
            .keys()
            .any(|file| self.host.view_of(*file) == view)
        {
            return false;
        }
        for file in self.host.files_of_view(view) {
            if self.host.view_of(file) == view {
                self.cancel_file(file);
            }
        }
        if self.host.release_view(view) {
            self.views_released += 1;
            return true;
        }
        false
    }

    /// Stores a header snapshot without touching the frontend list.
    fn remember_header(&mut self, file: FileId, header: Vec<Diagnostic>) {
        let Some(path) = self.host.vfs().path(file) else {
            return;
        };
        let Some(uri) = uri_of(path) else {
            return;
        };
        self.published
            .entry(file)
            .or_insert_with(|| PublishedFile {
                uri,
                frontend: None,
                union: None,
                header: Vec::new(),
            })
            .header = header;
    }

    /// Schedules a full aggregate for every file whose header changed.
    fn apply_header_pass(&mut self, entries: Vec<(FileId, Vec<Diagnostic>)>) {
        let now = Instant::now();
        for (file, header) in entries {
            let Some(path) = self.host.vfs().path(file) else {
                continue;
            };
            let Some(uri) = uri_of(path) else {
                continue;
            };
            let changed = {
                let entry = self.published.entry(file).or_insert_with(|| PublishedFile {
                    uri,
                    frontend: None,
                    union: None,
                    header: Vec::new(),
                });
                let changed = entry.header != header;
                entry.header = header;
                changed
            };
            if changed {
                let version = self.host.vfs().overlay_version(file);
                self.schedule_file(file, version, true, now);
            }
        }
    }

    fn version_matches(&self, file: FileId, version: Option<i32>) -> bool {
        self.host.vfs().overlay_version(file) == version
    }

    /// Stores the frontend list of one file and schedules the union publish.
    fn publish_diagnostics(
        &mut self,
        file: FileId,
        version: Option<i32>,
        diagnostics: Vec<LspDiagnostic>,
        digest: u64,
    ) {
        if self.pull_diagnostics {
            return;
        }
        let vfs = self.host.vfs();
        let Some(path) = vfs.path(file) else {
            return;
        };
        let Some(uri) = uri_of(path) else {
            return;
        };
        let entry = self.published.entry(file).or_insert_with(|| PublishedFile {
            uri,
            frontend: None,
            union: None,
            header: Vec::new(),
        });
        entry.frontend = (!diagnostics.is_empty()).then_some(PublishedList {
            digest,
            version,
            diagnostics: Arc::new(diagnostics),
        });
        self.publish_union(file);
    }

    /// Schedules the de-duplicated, capped union computation and serialization.
    fn publish_union(&mut self, file: FileId) {
        if self.pull_diagnostics {
            return;
        }
        if !self.published.contains_key(&file) {
            let Some(path) = self.host.vfs().path(file) else {
                return;
            };
            let Some(uri) = uri_of(path) else {
                return;
            };
            self.published.insert(
                file,
                PublishedFile {
                    uri,
                    frontend: None,
                    union: None,
                    header: Vec::new(),
                },
            );
        }
        let Some(entry) = self.published.get(&file) else {
            return;
        };
        let uri = entry.uri.clone();
        let frontend = entry
            .frontend
            .as_ref()
            .map(|list| Arc::clone(&list.diagnostics));
        let check = self.check_lists.get(&file).map(Arc::clone);
        let version = self.host.vfs().overlay_version(file).or_else(|| {
            entry
                .union
                .as_ref()
                .and_then(|list| list.version)
                .or_else(|| entry.frontend.as_ref().and_then(|list| list.version))
        });
        let previous_digest = entry.union.as_ref().map(|list| list.digest);
        let previous_present = entry.union.is_some();
        let max_per_file = self.config.diagnostics.max_per_file;
        self.next_publish_generation = self.next_publish_generation.wrapping_add(1);
        let generation = self.next_publish_generation;
        self.publish_generations.insert(file, generation);
        let events = self.events.clone();
        let task = Task::new(move || {
            let result = match panic::catch_unwind(AssertUnwindSafe(|| {
                let mut diagnostics: Vec<LspDiagnostic> =
                    frontend.map(|list| (*list).clone()).unwrap_or_default();
                if let Some(check) = check {
                    diagnostics.extend(check.iter().cloned());
                }
                let (diagnostics, truncated) =
                    diagnostics_protocol::cap_diagnostics(diagnostics, max_per_file);
                if truncated {
                    increment(Counter::DiagnosticTruncations);
                }
                let digest = diagnostics_protocol::diagnostics_digest(&diagnostics);
                let empty = diagnostics.is_empty();
                let needs_notify = if empty {
                    previous_present
                } else {
                    previous_digest != Some(digest)
                };
                let message = if needs_notify {
                    Some(diagnostics_protocol::prepare_publish_notification(
                        uri,
                        version,
                        diagnostics.clone(),
                    )?)
                } else {
                    None
                };
                Ok::<_, serde_json::Error>(PublishOutcome {
                    diagnostics,
                    digest,
                    version,
                    message,
                    empty,
                })
            })) {
                Ok(Ok(outcome)) => Ok(outcome),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("the publish task panicked".to_owned()),
            };
            let _ = events.send_internal(Event::TaskFinished(Box::new(TaskOutcome::Publish {
                file,
                generation,
                result,
            })));
        });
        if !self.pool.spawn(Lane::Background, task) {
            self.logger.warn(format!(
                "could not schedule diagnostics publish for file {file:?}"
            ));
        }
    }

    /// Drops both sources of one file and publishes the resulting clear.
    fn clear_diagnostics(&mut self, file: FileId, _version: Option<i32>) {
        if self.check_lists.remove(&file).is_some() {
            self.bump_checker_epoch();
        }
        self.publish_generations.remove(&file);
        let Some(entry) = self.published.get_mut(&file) else {
            return;
        };
        entry.frontend = None;
        let Some(list) = entry.union.take() else {
            return;
        };
        let uri = entry.uri.clone();
        let version = self.host.vfs().overlay_version(file).or(list.version);
        self.notify(
            "textDocument/publishDiagnostics",
            PublishDiagnosticsParams {
                uri,
                diagnostics: Vec::new(),
                version,
            },
        );
    }

    /// Sends an empty list for every file with a published union.
    fn clear_published(&mut self) {
        self.stop_checker();
        self.check_lists.clear();
        self.bump_checker_epoch();
        self.publish_generations.clear();
        let clears: Vec<(Uri, Option<i32>)> = self
            .published
            .values()
            .filter_map(|published| {
                published
                    .union
                    .as_ref()
                    .map(|list| (published.uri.clone(), list.version))
            })
            .collect();
        for (uri, version) in clears {
            self.notify(
                "textDocument/publishDiagnostics",
                PublishDiagnosticsParams {
                    uri,
                    diagnostics: Vec::new(),
                    version,
                },
            );
        }
        self.published.clear();
        self.request_diagnostic_refresh();
    }

    fn respond_cancelled(&self, id: &RequestId, reason: Cancelled) {
        if reason == Cancelled::Stale {
            increment(Counter::StaleResults);
        }
        if reason == Cancelled::Deadline {
            increment(Counter::ServerCancelled);
        }
        let (code, message) = match reason {
            Cancelled::Requested => (error_codes::REQUEST_CANCELLED, "request cancelled"),
            Cancelled::Stale => (
                error_codes::CONTENT_MODIFIED,
                "the document changed while the request ran",
            ),
            Cancelled::Deadline => (
                error_codes::SERVER_CANCELLED,
                "the request deadline expired",
            ),
        };
        self.respond_error(id, code, message);
    }

    fn finish_prepared(&mut self, id: &RequestId, outcome: PreparedOutcome) {
        match outcome {
            PreparedOutcome::Ready(message) => self.send_prepared(*message),
            PreparedOutcome::Cancelled(reason) => self.respond_cancelled(id, reason),
            PreparedOutcome::Stale => self.respond_cancelled(id, Cancelled::Stale),
            PreparedOutcome::Failed(error) => {
                increment(Counter::PreparationFailures);
                self.logger
                    .error(format!("could not prepare a response: {error}"));
                self.respond_error(id, error_codes::INTERNAL_ERROR, "internal error");
            }
        }
    }

    fn respond_null(&self, id: &RequestId) {
        self.send_prepared(PreparedMessage::null_result(id.clone()));
    }

    /// Moves the completion group of a stale attempt to the current key.
    fn rekey_completion_group(
        &mut self,
        old_key: completion_protocol::CompletionKey,
        file: FileId,
        offset: u32,
        options: CompletionOptions,
    ) {
        let new_key = completion_protocol::CompletionKey::new(
            self.file_stamp(file),
            offset,
            options,
            self.completion_client.presentation(),
        );
        if new_key == old_key {
            return;
        }
        if let Some(group) = self.completion_groups.remove(&old_key) {
            self.completion_leaders
                .insert(group.leader.clone(), new_key);
            self.completion_groups.insert(new_key, group);
        }
    }

    /// Removes the group of a finished leader without answering its followers.
    fn take_completion_group(
        &mut self,
        key: completion_protocol::CompletionKey,
    ) -> Option<CompletionGroup> {
        let group = self.completion_groups.remove(&key)?;
        self.completion_leaders.remove(&group.leader);
        Some(group)
    }

    /// Answers every follower with the leader's complete cached result.
    fn finish_completion_followers(
        &mut self,
        key: completion_protocol::CompletionKey,
        result: Option<&Arc<PreparedCompletion>>,
        empty: bool,
    ) {
        let Some(group) = self.take_completion_group(key) else {
            return;
        };
        let mut retry = Vec::new();
        for follower in group.followers {
            if let Some(reason) = follower.token.reason() {
                if self.in_flight.remove(&follower.id).is_some() {
                    self.respond_cancelled(&follower.id, reason);
                } else {
                    increment(Counter::DroppedResults);
                }
                continue;
            }
            if let Some(result) = result {
                self.in_flight.remove(&follower.id);
                self.respond_cached_completion(follower.id, result);
            } else if empty {
                self.in_flight.remove(&follower.id);
                self.respond_empty_completion(&follower.id);
            } else {
                retry.push(follower);
            }
        }
        if !retry.is_empty() {
            self.resume_completion_group(key, retry);
        }
    }

    /// Answers every follower with the leader's final cancellation reason.
    fn cancel_completion_followers(
        &mut self,
        key: completion_protocol::CompletionKey,
        reason: Cancelled,
    ) {
        let Some(group) = self.take_completion_group(key) else {
            return;
        };
        for follower in group.followers {
            if self.in_flight.remove(&follower.id).is_none() {
                increment(Counter::DroppedResults);
                continue;
            }
            let reason = follower.token.reason().unwrap_or(reason);
            self.respond_cancelled(&follower.id, reason);
        }
    }

    /// Retries a list of waiting requests as a new completion group.
    fn resume_completion_group(
        &mut self,
        key: completion_protocol::CompletionKey,
        candidates: Vec<CompletionWaiter>,
    ) {
        let mut active = Vec::new();
        for follower in candidates {
            if let Some(reason) = follower.token.reason() {
                if self.in_flight.remove(&follower.id).is_some() {
                    self.respond_cancelled(&follower.id, reason);
                } else {
                    increment(Counter::DroppedResults);
                }
            } else {
                active.push(follower);
            }
        }
        let Some(leader) = active.first().cloned() else {
            return;
        };
        active.remove(0);
        let deadline = self
            .test_completion_deadline
            .unwrap_or_else(|| feature_deadline(COMPLETION_DEADLINE));
        let token = CancellationToken::new().with_deadline(deadline);
        self.in_flight
            .insert(leader.id.clone(), InFlight::new(leader.file, token.clone()));
        self.completion_leaders.insert(leader.id.clone(), key);
        self.completion_groups.insert(
            key,
            CompletionGroup {
                leader: leader.id.clone(),
                followers: active,
            },
        );
        self.spawn_completion(
            leader.id,
            CompletionAttempt {
                file: leader.file,
                offset: leader.offset,
                options: leader.options,
                token,
                attempts: 0,
                started: Instant::now(),
            },
        );
    }

    fn respond_cached_completion(&mut self, id: RequestId, result: &PreparedCompletion) {
        self.last_completion_deadline = false;
        self.completion_items = result.items as u64;
        self.completion_auto_imports = result.auto_imports as u64;
        if result.is_incomplete {
            self.completion_incomplete += 1;
        }
        self.send_prepared(PreparedMessage::raw_result(id, result.body.clone()));
    }

    fn send_prepared(&self, message: PreparedMessage) {
        crate::prepared::enqueue_prepared(&self.outgoing, &self.events, &self.logger, message);
    }

    fn respond(&self, id: RequestId, value: impl Serialize + Send + 'static) {
        if !self.serializer.response(id.clone(), value) {
            increment(Counter::BusyResponses);
            self.send_prepared(PreparedMessage::error(
                id,
                RpcError::new(
                    error_codes::SERVER_BUSY,
                    "the server is busy; retry the request",
                ),
            ));
        }
    }

    fn respond_error(&self, id: &RequestId, code: i32, message: impl Into<String>) {
        self.send_prepared(PreparedMessage::error(
            id.clone(),
            RpcError::new(code, message),
        ));
    }

    fn respond_busy(&self, id: &RequestId) {
        increment(Counter::BusyResponses);
        self.respond_error(
            id,
            error_codes::SERVER_BUSY,
            "the server is busy; retry the request",
        );
    }

    fn notify(&self, method: &str, params: impl Serialize + Send + 'static) {
        if self.serializer.notification(method.to_owned(), params) {
            if method == "textDocument/publishDiagnostics" {
                increment(Counter::DiagnosticsPublished);
            }
        } else {
            increment(Counter::DroppedNotifications);
            self.logger.debug(format!(
                "dropping `{method}` because the serialization queue is full"
            ));
        }
    }
}

fn queue_stats_json(stats: OutgoingStats) -> serde_json::Value {
    serde_json::json!({
        "messages": stats.messages,
        "bytes": stats.bytes,
        "peakMessages": stats.peak_messages,
        "peakBytes": stats.peak_bytes,
        "coalesced": stats.coalesced,
        "dropped": stats.dropped,
        "writtenMessages": stats.written_messages,
        "writtenBytes": stats.written_bytes,
    })
}

/// Converts a client inlay-hint range to byte offsets with the current index.
fn inlay_range(index: &LineIndex, encoding: PositionEncoding, range: LspRange) -> TextRange {
    TextRange::new(
        index.offset(range.start.line, range.start.character, encoding),
        index.offset(range.end.line, range.end.character, encoding),
    )
}

fn one_line(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(400).collect()
}

/// Returns whether a completion deadline expiry earns its one cold retry.
///
/// A soft deadline is not a client cancellation: when the first attempt ran out
/// of budget, the one retry gets the cold budget instead of returning `-32800`.
fn completion_deadline_retry(attempts: u32, requested: bool, deadline_expired: bool) -> bool {
    attempts == 0 && !requested && deadline_expired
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

#[cfg(test)]
mod retry_tests {
    use super::completion_deadline_retry;

    #[test]
    fn a_completion_deadline_expiry_gets_one_cold_retry_but_cancel_does_not() {
        assert!(completion_deadline_retry(0, false, true));
        assert!(!completion_deadline_retry(1, false, true));
        assert!(!completion_deadline_retry(0, true, true));
        assert!(!completion_deadline_retry(0, false, false));
    }
}

#[cfg(test)]
mod document_sync_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use seal_ide::{CancellationToken, Cancelled, CompletionOptions};
    use seal_lsp_rpc::outgoing::OutgoingReceiver;
    use seal_lsp_rpc::{Outgoing, RequestId, ResponseBody, error_codes};
    use seal_vfs::VfsPath;

    use super::{InFlight, InlayHintGroup, InlayHintWaiter, Server, TaskOutcome};
    use crate::completion::CompletionKey;
    use crate::document_state::DocumentState;
    use crate::freshness::GateDecision;
    use crate::logging::{Level, Logger};
    use crate::prepared::PreparedOutcome;
    use crate::sync;
    use crate::transport::{EventMailbox, EventReceiver, TransportLimits};
    use seal_lsp_rpc::outgoing::OutgoingQueue;

    fn server() -> (Server, OutgoingReceiver, EventReceiver) {
        let limits = TransportLimits::default();
        let mailbox = EventMailbox::new(&limits).expect("lanes");
        let events_receiver = mailbox.receiver();
        let outgoing = OutgoingQueue::new(limits.outgoing);
        let receiver = outgoing.receiver();
        let server = Server::new(
            mailbox.sender(),
            outgoing.sender(),
            Logger::new(None, Level::Off),
            1,
            false,
            limits,
        )
        .expect("the server starts");
        (server, receiver, events_receiver)
    }

    #[test]
    fn an_ignored_vfs_update_desynchronizes_once_and_warns_once() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/ignored.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("abc"), 2, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        server.documents.mark_synced(path.clone(), 2, 3, true);

        let stale = sync::change_batch(&path, Arc::from("abcd"), 1);
        assert!(server.apply_document_batch(&path, stale).is_none());
        assert_eq!(server.documents.state(&path), DocumentState::Desynchronized);
        assert_eq!(server.ignored_sync_updates, 1);
        assert_eq!(server.document_warnings, 1);
        let warning = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the warning is queued");
        match warning {
            Outgoing::Notification { method, params, .. } => {
                assert_eq!(method, "window/showMessage");
                assert!(
                    params.get().contains("ignored") || params.get().contains("paused"),
                    "{}",
                    params.get()
                );
            }
            _ => panic!("expected a showMessage notification"),
        }

        server.handle_vfs_ignored(&path);
        assert_eq!(server.ignored_sync_updates, 2);
        assert_eq!(server.document_warnings, 1);
        assert!(
            receiver.recv_timeout(Duration::from_millis(10)).is_err(),
            "the repeated ignored update must not warn again"
        );
        assert_eq!(server.document_failures, 2);
    }

    #[test]
    fn a_stale_empty_token_result_is_never_served() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/tokens.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path.clone(), 1, 1, true);
        let old = server.file_stamp(file);
        let update = sync::change_batch(&path, Arc::from("func f() {}\n"), 2);
        let change = server.host.vfs().apply(&update);
        server.host.apply_vfs_change(&change);
        server.documents.mark_synced(path, 2, 12, false);

        let id = RequestId::Number(1);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, CancellationToken::new()));
        server.finish(TaskOutcome::Tokens {
            id: id.clone(),
            file,
            outcome: crate::prepared::PreparedOutcome::ready(
                crate::prepared::PreparedMessage::empty_array_result(id.clone()),
            ),
            cache: None,
            remove_cache: false,
            previous: None,
            stamp: old,
            attempts: 1,
            started: Instant::now(),
        });
        let message = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the response is queued");
        match message {
            Outgoing::Response {
                body: ResponseBody::Error { error },
                ..
            } => assert_eq!(error.code, error_codes::CONTENT_MODIFIED),
            Outgoing::Response { .. } => panic!("expected an error response"),
            _ => panic!("expected a response"),
        }
        assert!(server.tokens.is_empty());
        assert_eq!(server.token_bytes, 0);
    }

    #[test]
    fn an_in_flight_inlay_payload_uses_its_configuration_snapshot() {
        let (mut server, receiver, events) = server();
        let path = VfsPath::parse("/ws/inlay-config.sl").expect("the path parses");
        let text = "func main() {}\n";
        let open = sync::open_batch(&path, Arc::from(text), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, text.len(), true);
        let stamp = server.file_stamp(file);
        let hints = Arc::new(seal_ide::InlayHints::new(
            vec![seal_ide::InlayHint {
                offset: 0,
                label: ": i32".to_owned(),
                category: seal_ide::InlayHintCategory::Type,
                kind: seal_ide::InlayHintKind::Type,
                padding_left: false,
                padding_right: true,
                tooltip: None,
            }],
            true,
        ));
        server.inlay_cache.insert(file, stamp, hints, |_| true);

        let id = RequestId::Number(60);
        let params = serde_json::value::RawValue::from_string(
            r#"{"textDocument":{"uri":"file:///ws/inlay-config.sl"},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}}}"#
                .to_owned(),
        )
        .expect("the params parse");
        server.inlay_hint_request(&id, Some(params));
        server.config.inlay_hints.enable = false;
        let event = events
            .recv_timeout(Duration::from_secs(1))
            .expect("the inlay task finishes");
        server.handle_event(event);
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the inlay response is queued");
        match response {
            Outgoing::Response {
                id: answered,
                body: ResponseBody::Result { result },
                ..
            } => {
                assert_eq!(answered, id);
                assert!(result.get().contains(": i32"), "{}", result.get());
            }
            _ => panic!("expected an inlay hints result"),
        }
    }

    #[test]
    fn a_prepared_raw_response_reaches_the_client_unchanged() {
        let (mut server, receiver, _events) = server();
        let id = RequestId::Number(41);
        let raw = r#"{"ok":true,"payload":"prepared-bytes"}"#;
        let message = crate::prepared::PreparedMessage::raw_result_json(id.clone(), raw.to_owned())
            .expect("raw JSON parses");
        let path = VfsPath::parse("/ws/prepared.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 1, true);
        let stamp = server.file_stamp(file);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, CancellationToken::new()));
        server.finish(TaskOutcome::ExpansionDocument {
            id: id.clone(),
            outcome: crate::prepared::PreparedOutcome::ready(message),
            stamp,
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the prepared response is queued");
        match response {
            Outgoing::Response {
                id: answered,
                body: ResponseBody::Result { result },
                ..
            } => {
                assert_eq!(answered, id);
                assert_eq!(result.get(), raw);
            }
            _ => panic!("expected a prepared result response"),
        }
    }

    #[test]
    fn a_serialization_failure_answers_a_valid_protocol_error() {
        let (mut server, receiver, _events) = server();
        let id = RequestId::Number(42);
        let path = VfsPath::parse("/ws/serialization.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 1, true);
        let stamp = server.file_stamp(file);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, CancellationToken::new()));
        server.finish(TaskOutcome::ExpansionDocument {
            id: id.clone(),
            outcome: crate::prepared::PreparedOutcome::Failed("injected failure".to_owned()),
            stamp,
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the error response is queued");
        match response {
            Outgoing::Response {
                id: answered,
                body: ResponseBody::Error { error },
                ..
            } => {
                assert_eq!(answered, id);
                assert_eq!(error.code, error_codes::INTERNAL_ERROR);
                assert_eq!(error.message, "internal error");
            }
            _ => panic!("expected an error response"),
        }
    }

    #[test]
    fn a_stale_prepared_payload_is_never_enqueued() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/stale-prepared.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path.clone(), 1, 1, true);
        let old = server.file_stamp(file);
        let update = sync::change_batch(&path, Arc::from("func f() {}\n"), 2);
        let change = server.host.vfs().apply(&update);
        server.host.apply_vfs_change(&change);
        server.documents.mark_synced(path, 2, 12, false);

        let id = RequestId::Number(43);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, CancellationToken::new()));
        let raw = r#"{"stale":"payload"}"#;
        let message = crate::prepared::PreparedMessage::raw_result_json(id.clone(), raw.to_owned())
            .expect("raw JSON parses");
        server.finish(TaskOutcome::Tokens {
            id: id.clone(),
            file,
            outcome: crate::prepared::PreparedOutcome::ready(message),
            cache: None,
            remove_cache: false,
            previous: None,
            stamp: old,
            attempts: 1,
            started: Instant::now(),
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the cancellation response is queued");
        match response {
            Outgoing::Response {
                id: answered,
                body: ResponseBody::Error { error },
                ..
            } => {
                assert_eq!(answered, id);
                assert_eq!(error.code, error_codes::CONTENT_MODIFIED);
            }
            _ => panic!("a stale prepared payload must never be served"),
        }
        assert!(server.tokens.is_empty());
    }

    #[test]
    fn a_deadline_token_result_is_server_cancelled_and_not_cached() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/token-deadline.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 1, true);
        let stamp = server.file_stamp(file);
        let before = seal_metrics::snapshot().counter(seal_metrics::Counter::ServerCancelled);
        let id = RequestId::Number(7);
        let token = CancellationToken::new().with_deadline(Duration::ZERO);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, token));
        server.finish(TaskOutcome::Tokens {
            id: id.clone(),
            file,
            outcome: PreparedOutcome::Cancelled(Cancelled::Deadline),
            cache: Some(crate::semantic::PackedTokens::default()),
            remove_cache: false,
            previous: None,
            stamp,
            attempts: 0,
            started: Instant::now(),
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the deadline response is queued");
        match response {
            Outgoing::Response {
                id: answered,
                body: ResponseBody::Error { error },
                ..
            } => {
                assert_eq!(answered, id);
                assert_eq!(error.code, error_codes::SERVER_CANCELLED);
            }
            _ => panic!("expected a server-cancelled error"),
        }
        assert!(server.tokens.is_empty());
        assert_eq!(server.token_bytes, 0);
        assert!(seal_metrics::snapshot().counter(seal_metrics::Counter::ServerCancelled) > before);
    }

    #[test]
    fn an_unknown_cancel_request_is_ignored_without_a_response() {
        let (mut server, receiver, _events) = server();
        let params = serde_json::value::RawValue::from_string(r#"{"id":999}"#.to_owned())
            .expect("the cancel params parse");
        server.cancel_request(Some(params));
        assert!(server.in_flight.is_empty());
        assert!(
            receiver.recv_timeout(Duration::from_millis(20)).is_err(),
            "cancelling an unknown request answers nothing"
        );
    }

    #[test]
    fn a_cancel_after_the_response_is_staged_answers_nothing_more() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/staged-cancel.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 1, true);
        let stamp = server.file_stamp(file);
        let id = RequestId::Number(501);
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, CancellationToken::new()));
        server.finish(TaskOutcome::ExpansionDocument {
            id: id.clone(),
            outcome: PreparedOutcome::ready(crate::prepared::PreparedMessage::empty_array_result(
                id.clone(),
            )),
            stamp,
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the response is staged once");
        match response {
            Outgoing::Response { id: answered, .. } => assert_eq!(answered, id),
            _ => panic!("expected a response"),
        }
        let before = seal_metrics::snapshot().counter(seal_metrics::Counter::CancelledRequests);
        let params = serde_json::value::RawValue::from_string(r#"{"id":501}"#.to_owned())
            .expect("the cancel params parse");
        server.cancel_request(Some(params));
        assert!(!server.in_flight.contains_key(&id));
        assert!(
            receiver.recv_timeout(Duration::from_millis(20)).is_err(),
            "a late cancel does not answer twice"
        );
        assert_eq!(
            seal_metrics::snapshot().counter(seal_metrics::Counter::CancelledRequests),
            before
        );
    }

    #[test]
    fn gate_decision_prefers_cancel_over_stale_over_deadline() {
        let (mut server, _receiver, _events) = server();
        let path = VfsPath::parse("/ws/gate.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path.clone(), 1, 1, true);
        let old = server.file_stamp(file);
        let update = sync::change_batch(&path, Arc::from("func f() {}\n"), 2);
        let change = server.host.vfs().apply(&update);
        server.host.apply_vfs_change(&change);
        server.documents.mark_synced(path, 2, 12, false);
        let current = server.file_stamp(file);
        assert_ne!(old, current);

        let cancelled = CancellationToken::new().with_deadline(Duration::ZERO);
        cancelled.mark_stale();
        cancelled.cancel();
        assert_eq!(
            server.gate_decision(old, Some(&InFlight::new(file, cancelled)), 0),
            GateDecision::Cancelled
        );

        let stale = CancellationToken::new();
        stale.mark_stale();
        let stale_entry = InFlight::new(file, stale.clone());
        assert_eq!(
            server.gate_decision(old, Some(&stale_entry), 0),
            GateDecision::Retry
        );
        assert_eq!(
            server.gate_decision(old, Some(&stale_entry), 1),
            GateDecision::ContentModified
        );
        assert_eq!(
            server.gate_decision(current, Some(&stale_entry), 0),
            GateDecision::ContentModified
        );

        let stale_deadline = CancellationToken::new().with_deadline(Duration::ZERO);
        stale_deadline.mark_stale();
        assert_eq!(
            server.gate_decision(old, Some(&InFlight::new(file, stale_deadline)), 0),
            GateDecision::ContentModified
        );

        let expired = CancellationToken::new().with_deadline(Duration::ZERO);
        let expired_entry = InFlight::new(file, expired);
        assert_eq!(
            server.gate_decision(current, Some(&expired_entry), 0),
            GateDecision::Accept
        );
        assert_eq!(
            server.gate_decision(old, Some(&expired_entry), 0),
            GateDecision::ContentModified
        );

        let fresh = InFlight::new(file, CancellationToken::new());
        assert_eq!(
            server.gate_decision(current, Some(&fresh), 0),
            GateDecision::Accept
        );
        assert_eq!(
            server.gate_decision(old, Some(&fresh), 0),
            GateDecision::Retry
        );
        assert_eq!(
            server.gate_decision(old, Some(&fresh), 1),
            GateDecision::ContentModified
        );
    }

    #[test]
    fn a_late_outcome_without_an_in_flight_entry_is_dropped_and_counted() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/late.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("x"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 1, true);
        let stamp = server.file_stamp(file);
        let before = seal_metrics::snapshot().counter(seal_metrics::Counter::DroppedResults);
        server.finish(TaskOutcome::ExpansionDocument {
            id: RequestId::Number(999),
            outcome: PreparedOutcome::Cancelled(Cancelled::Requested),
            stamp,
        });
        assert!(receiver.recv_timeout(Duration::from_millis(20)).is_err());
        assert!(seal_metrics::snapshot().counter(seal_metrics::Counter::DroppedResults) > before);
    }

    #[test]
    fn a_cancelled_completion_never_populates_the_completion_cache() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/completion-cancel.sl").expect("the path parses");
        let text = "func main() {}\n";
        let open = sync::open_batch(&path, Arc::from(text), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, text.len(), true);
        let stamp = server.file_stamp(file);
        let id = RequestId::Number(11);
        let key = CompletionKey::new(
            stamp,
            0,
            CompletionOptions::default(),
            server.completion_client.presentation(),
        );
        let token = CancellationToken::new();
        token.cancel();
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, token));
        server.completion_leaders.insert(id.clone(), key);
        server.completion_groups.insert(
            key,
            super::CompletionGroup {
                leader: id.clone(),
                followers: Vec::new(),
            },
        );
        let cache = Arc::new(crate::completion::PreparedCompletion {
            body: serde_json::value::RawValue::from_string(
                r#"{"isIncomplete":false,"items":[]}"#.to_owned(),
            )
            .expect("the body parses"),
            items: 0,
            auto_imports: 0,
            is_incomplete: false,
            bytes: 32,
        });
        server.finish(TaskOutcome::Completion {
            id: id.clone(),
            file,
            offset: 0,
            key,
            outcome: PreparedOutcome::Cancelled(Cancelled::Requested),
            present: true,
            items: 1,
            auto_imports: 0,
            is_incomplete: false,
            cache: Some(cache),
            stamp,
            attempts: 0,
            started: Instant::now(),
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the cancel response is queued");
        match response {
            Outgoing::Response {
                body: ResponseBody::Error { error },
                ..
            } => assert_eq!(error.code, error_codes::REQUEST_CANCELLED),
            _ => panic!("expected a request-cancelled error"),
        }
        let stats = server.completion_cache.stats();
        assert_eq!(stats.entries, 0);
        assert_eq!(stats.bytes, 0);
    }

    #[test]
    fn a_deadline_inlay_result_is_not_cached_and_answers_server_cancelled() {
        let (mut server, receiver, _events) = server();
        let path = VfsPath::parse("/ws/inlay-deadline.sl").expect("the path parses");
        let text = "func main() {}\n";
        let open = sync::open_batch(&path, Arc::from(text), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, text.len(), true);
        let stamp = server.file_stamp(file);
        let id = RequestId::Number(12);
        let waiter_token = CancellationToken::new();
        server
            .in_flight
            .insert(id.clone(), InFlight::new(file, waiter_token.clone()));
        server.inlay_groups.insert(
            file,
            InlayHintGroup {
                stamp,
                token: CancellationToken::new(),
                waiters: vec![InlayHintWaiter {
                    id: id.clone(),
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(0, 0),
                        lsp_types::Position::new(0, 1),
                    ),
                    token: waiter_token,
                }],
                config: server.config.inlay_hints,
                preloaded: None,
                started: Instant::now(),
                retries: 1,
                incomplete_retried: false,
            },
        );
        server.finish(TaskOutcome::InlayHints {
            file,
            result: Err(Cancelled::Deadline),
            replies: Vec::new(),
            stamp,
            retries: 1,
            incomplete_retried: false,
            started: Instant::now(),
        });
        let response = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("the deadline response is queued");
        match response {
            Outgoing::Response {
                body: ResponseBody::Error { error },
                ..
            } => assert_eq!(error.code, error_codes::SERVER_CANCELLED),
            _ => panic!("expected a server-cancelled error"),
        }
        let stats = server.inlay_cache.stats();
        assert_eq!(stats.files, 0);
        assert_eq!(stats.bytes, 0);
    }

    #[test]
    fn a_deadline_background_diagnostic_is_rescheduled_not_failed() {
        let (mut server, _receiver, _events) = server();
        let path = VfsPath::parse("/ws/background-deadline.sl").expect("the path parses");
        let open = sync::open_batch(&path, Arc::from("func main() {}\n"), 1, false);
        let change = server.host.vfs().apply(&open);
        server.host.apply_vfs_change(&change);
        let file = server.host.vfs().file_id(&path).expect("the file exists");
        server.documents.mark_synced(path, 1, 15, true);
        let stamp = server.file_stamp(file);
        let generation = server.generation;
        server.finish(TaskOutcome::Diagnostics {
            file,
            version: Some(1),
            stamp,
            generation,
            header: None,
            body: None,
            full: false,
            result: Err(Cancelled::Deadline),
            digest: 0,
        });
        assert_eq!(server.diagnostics_failures, 0);
        assert!(server.pending_diagnostics.contains_key(&file));
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use lsp_types::{
        Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, NumberOrString,
        Position, Range,
    };

    use seal_ide::AnalysisStamp;
    use seal_vfs::FileId;

    use crate::diagnostics::{cap_diagnostics, diagnostics_digest};
    use crate::freshness::{DocumentStamp, FreshnessStamp, pull_result_id, token_result_id};

    fn diagnostic(line: u32, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range::new(Position::new(line, 0), Position::new(line, 1)),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String("E1".to_owned())),
            code_description: None,
            source: Some("seal".to_owned()),
            message: message.to_owned(),
            related_information: None,
            tags: None,
            data: None,
        }
    }

    #[test]
    fn the_digest_is_stable_and_covers_the_visible_fields() {
        let base = diagnostic(1, "same");
        let second = diagnostic(1, "same");
        assert_eq!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(std::slice::from_ref(&second))
        );
        assert_ne!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(&[diagnostic(1, "different")])
        );
        assert_ne!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(&[diagnostic(2, "same")])
        );
        let mut tagged = base.clone();
        tagged.tags = Some(vec![lsp_types::DiagnosticTag::UNNECESSARY]);
        assert_ne!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(std::slice::from_ref(&tagged))
        );
        let mut data = base.clone();
        data.data = Some(serde_json::json!({"code": "E1"}));
        assert_ne!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(std::slice::from_ref(&data))
        );
        let mut related = base.clone();
        related.related_information = Some(vec![DiagnosticRelatedInformation {
            location: Location {
                uri: "file:///ws/other.sl".parse().expect("URI"),
                range: Range::new(Position::new(4, 0), Position::new(4, 2)),
            },
            message: "other".to_owned(),
        }]);
        assert_ne!(
            diagnostics_digest(std::slice::from_ref(&base)),
            diagnostics_digest(std::slice::from_ref(&related))
        );
    }

    fn stamp(version: i32) -> FreshnessStamp {
        FreshnessStamp {
            document: DocumentStamp::new(FileId::synthetic(0), Some(version), Some("text"), 1),
            analysis: AnalysisStamp {
                revision: 1,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        }
    }

    #[test]
    fn a_result_id_names_the_stamp_and_digest() {
        let first = stamp(3);
        let second = stamp(4);
        let id = pull_result_id(&first, 0xab);
        assert!(id.starts_with(&token_result_id(&first)));
        assert!(id.ends_with(":00000000000000ab"));
        assert_ne!(id, pull_result_id(&second, 0xab));
        assert_ne!(id, pull_result_id(&first, 0xac));
    }

    #[test]
    fn the_cap_keeps_the_first_diagnostics() {
        let diagnostics = vec![diagnostic(1, "one"), diagnostic(2, "two")];
        let (kept, truncated) = cap_diagnostics(diagnostics, 1);
        assert_eq!(kept.len(), 1);
        assert!(truncated);
        let (empty, truncated) = cap_diagnostics(vec![diagnostic(1, "one")], 0);
        assert!(empty.is_empty());
        assert!(truncated);
    }
}
