//! Bounded transport actors: reader admission, writer draining, and overflow
//! policy.
//!
//! The reader never blocks on a full queue. Control messages have a reserved
//! lane; data requests overflow with `SERVER_BUSY`, document-sync
//! notifications overflow into a lightweight desynchronization event, and
//! other data notifications are dropped with a counter. The writer owns the
//! serialization buffer and reports transport failures back to the loop.

use std::io::{self, BufRead, Write};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use seal_lsp_rpc::outgoing::{OutgoingLimits, OutgoingReceiver, OutgoingSender};
use seal_lsp_rpc::queue::{
    LaneStats, Limits, PriorityQueue, PrioritySender, RecvTimeoutError as QueueRecvError, SendError,
};
use seal_lsp_rpc::{
    FrameReader, FrameWriter, Incoming, Outgoing, RequestId, RpcError, error_codes,
};
use seal_metrics::{Counter, Gauge, increment, set_gauge};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::logging::Logger;
use crate::server::Event;

/// The priority lane for control messages and lifecycle events.
pub(crate) const LANE_CONTROL: usize = 0;
/// The priority lane for task outcomes and checker events.
pub(crate) const LANE_INTERNAL: usize = 1;
/// The priority lane for ordinary client data messages.
pub(crate) const LANE_DATA: usize = 2;

/// The default limits and deadlines of the transport actors.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TransportLimits {
    /// Control lane limits.
    pub(crate) control: Limits,
    /// Internal event lane limits.
    pub(crate) internal: Limits,
    /// Data ingress lane limits.
    pub(crate) data: Limits,
    /// Outgoing queue limits.
    pub(crate) outgoing: OutgoingLimits,
    /// How long an uncoalescible overflow waits before the connection closes.
    pub(crate) outgoing_grace: Duration,
    /// How long a clean shutdown waits for each actor.
    pub(crate) join_timeout: Duration,
}

impl Default for TransportLimits {
    fn default() -> Self {
        Self {
            control: Limits::new(256, 8 * 1024 * 1024),
            internal: Limits::new(1024, 128 * 1024 * 1024),
            data: Limits::new(512, 64 * 1024 * 1024),
            outgoing: OutgoingLimits::new(2048, 64 * 1024 * 1024),
            outgoing_grace: Duration::from_millis(250),
            join_timeout: Duration::from_millis(250),
        }
    }
}

impl TransportLimits {
    /// Builds transport limits from optional test environment overrides.
    ///
    /// Production runs leave the variables unset. The overrides let the
    /// stalled-client and flood tests use small, deterministic queues.
    pub(crate) fn from_env() -> Self {
        let mut limits = Self::default();
        if let Some(value) = env_usize("SEAL_LSP_TEST_INGRESS_MESSAGES") {
            limits.data.max_messages = value;
            limits.control.max_messages = value.max(2);
        }
        if let Some(value) = env_usize("SEAL_LSP_TEST_INGRESS_BYTES") {
            limits.data.max_bytes = value;
        }
        if let Some(value) = env_usize("SEAL_LSP_TEST_OUTGOING_MESSAGES") {
            limits.outgoing.max_messages = value.max(2);
        }
        if let Some(value) = env_usize("SEAL_LSP_TEST_OUTGOING_BYTES") {
            limits.outgoing.max_bytes = value.max(128);
        }
        if let Some(value) = env_usize("SEAL_LSP_TEST_OUTGOING_GRACE_MS") {
            limits.outgoing_grace = Duration::from_millis(value as u64);
        }
        if let Some(value) = env_usize("SEAL_LSP_TEST_JOIN_TIMEOUT_MS") {
            limits.join_timeout = Duration::from_millis(value as u64);
        }
        limits
    }
}

fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
}

/// The event queue shared by the reader, workers, checker actor, and loop.
pub(crate) struct EventMailbox {
    queue: PriorityQueue<Event>,
}

impl EventMailbox {
    /// Creates the mailbox with control, internal, and data lanes.
    pub(crate) fn new(limits: &TransportLimits) -> Option<Self> {
        Some(Self {
            queue: PriorityQueue::new(&[limits.control, limits.internal, limits.data])?,
        })
    }

    /// Creates a sender handle.
    pub(crate) fn sender(&self) -> EventSender {
        EventSender {
            sender: self.queue.sender(),
        }
    }

    /// Creates the single receiver handle.
    pub(crate) fn receiver(&self) -> EventReceiver {
        EventReceiver {
            receiver: self.queue.receiver(),
        }
    }
}

/// The sending side of the server event queue.
#[derive(Clone)]
pub(crate) struct EventSender {
    sender: PrioritySender<Event>,
}

impl EventSender {
    /// Tries to enqueue a control event without blocking.
    pub(crate) fn try_control(&self, event: Event) -> Result<(), SendError> {
        let bytes = event.accounted_bytes();
        self.sender.try_send(LANE_CONTROL, event, bytes)
    }

    /// Enqueues an internal event, waiting for internal-lane space.
    pub(crate) fn send_internal(&self, event: Event) -> Result<(), SendError> {
        let bytes = event.accounted_bytes();
        self.sender.send(LANE_INTERNAL, event, bytes)
    }

    /// Returns the accounting of every inbound lane.
    pub(crate) fn stats(&self) -> Vec<LaneStats> {
        self.sender.stats()
    }
}

/// The receiving side of the server event queue.
pub(crate) struct EventReceiver {
    receiver: seal_lsp_rpc::queue::PriorityReceiver<Event>,
}

impl EventReceiver {
    /// Receives the highest-priority event, waiting up to `timeout`.
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<Event, QueueRecvError> {
        self.receiver.recv_timeout(timeout)
    }

    /// Receives the highest-priority event.
    pub(crate) fn recv(&self) -> Result<Event, QueueRecvError> {
        self.receiver.recv()
    }

    /// Closes the mailbox and wakes blocked senders.
    pub(crate) fn close(&self) {
        self.receiver.close();
    }
}

/// Starts the stdin reader thread.
pub(crate) fn spawn_reader(
    sender: EventSender,
    outgoing: OutgoingSender,
    logger: Logger,
) -> io::Result<JoinHandle<()>> {
    let thread_logger = logger.clone();
    thread::Builder::new()
        .name("seal-lsp-reader".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            run_reader(stdin.lock(), sender, outgoing, &thread_logger);
        })
}

/// Runs the reader loop over any buffered input.
pub(crate) fn run_reader<R: BufRead>(
    reader: R,
    sender: EventSender,
    outgoing: OutgoingSender,
    logger: &Logger,
) {
    let mut frames = FrameReader::new(reader);
    loop {
        match frames.read() {
            Ok(Some(message)) => {
                if !admit_incoming(message, &sender, &outgoing, logger) {
                    return;
                }
            }
            Ok(None) => break,
            Err(error) => {
                report_frame_error(logger, &error);
                break;
            }
        }
    }
    let _ = sender.try_control(Event::ReaderClosed);
}

/// Reports a framing failure without treating a clean partial-EOF close as one.
fn report_frame_error(logger: &Logger, error: &seal_lsp_rpc::FrameError) {
    match error {
        seal_lsp_rpc::FrameError::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            logger.debug("input ended in the middle of a message");
        }
        _ => logger.error(format!("input framing failed: {error}")),
    }
}

/// Classifies a client message into the control lane or the data lane.
pub(crate) fn is_control_message(message: &Incoming) -> bool {
    match message {
        Incoming::Request { method, .. } => matches!(method.as_str(), "initialize" | "shutdown"),
        Incoming::Notification { method, .. } => {
            matches!(method.as_str(), "initialized" | "exit" | "$/cancelRequest")
        }
        Incoming::Invalid { .. } | Incoming::Response { .. } => true,
    }
}

/// Returns whether a method is one of the document-sync notifications.
pub(crate) fn is_document_sync_method(method: &str) -> bool {
    matches!(
        method,
        "textDocument/didOpen"
            | "textDocument/didChange"
            | "textDocument/didClose"
            | "textDocument/didSave"
    )
}

/// Admits one client message, applying the non-blocking overflow policy.
///
/// Returns `false` when the mailbox is closed and the reader should stop.
pub(crate) fn admit_incoming(
    message: Incoming,
    sender: &EventSender,
    outgoing: &OutgoingSender,
    logger: &Logger,
) -> bool {
    if is_control_message(&message) {
        let bytes = message.accounted_bytes();
        match sender
            .sender
            .try_push(LANE_CONTROL, Event::Incoming(message), bytes)
        {
            Ok(()) => true,
            Err((event, SendError::Closed)) => {
                drop(event);
                false
            }
            Err((Event::Incoming(message), SendError::Full)) => {
                handle_control_overflow(message, outgoing, sender, logger)
            }
            Err((event, SendError::Full)) => {
                drop(event);
                increment(Counter::DroppedNotifications);
                true
            }
        }
    } else {
        let bytes = message.accounted_bytes();
        match sender
            .sender
            .try_push(LANE_DATA, Event::Incoming(message), bytes)
        {
            Ok(()) => true,
            Err((event, SendError::Closed)) => {
                drop(event);
                false
            }
            Err((Event::Incoming(message), SendError::Full)) => {
                handle_data_overflow(message, outgoing, sender, logger);
                true
            }
            Err((event, SendError::Full)) => {
                drop(event);
                increment(Counter::DroppedNotifications);
                true
            }
        }
    }
}

fn handle_control_overflow(
    message: Incoming,
    outgoing: &OutgoingSender,
    sender: &EventSender,
    logger: &Logger,
) -> bool {
    match message {
        Incoming::Request { id, .. } => {
            respond_busy(outgoing, sender, logger, id);
        }
        Incoming::Notification { method, .. } => {
            increment(Counter::DroppedNotifications);
            logger.warn(format!(
                "dropping control notification `{method}` because the control queue is full"
            ));
        }
        Incoming::Invalid { error, .. } => {
            logger.warn(format!(
                "dropping protocol error because the control queue is full: {error}"
            ));
        }
        Incoming::Response { .. } => {}
    }
    true
}

fn handle_data_overflow(
    message: Incoming,
    outgoing: &OutgoingSender,
    sender: &EventSender,
    logger: &Logger,
) {
    match message {
        Incoming::Request { id, .. } => {
            respond_busy(outgoing, sender, logger, id);
        }
        Incoming::Notification { method, params } => {
            increment(Counter::DroppedNotifications);
            if is_document_sync_method(&method) {
                let uri = extract_document_uri(params.as_deref());
                let bytes = uri.as_ref().map_or(64, |uri| 64 + uri.len());
                let event = Event::DroppedSync { uri };
                if sender.sender.try_push(LANE_CONTROL, event, bytes).is_err() {
                    logger.error(
                        "dropping a document-sync overflow event because the control queue is full",
                    );
                }
            } else {
                logger.debug(format!(
                    "dropping notification `{method}` because the data queue is full"
                ));
            }
        }
        Incoming::Invalid { error, .. } => {
            increment(Counter::DroppedNotifications);
            logger.warn(format!(
                "dropping protocol error because the data queue is full: {error}"
            ));
        }
        Incoming::Response { .. } => {}
    }
}

fn respond_busy(outgoing: &OutgoingSender, sender: &EventSender, logger: &Logger, id: RequestId) {
    increment(Counter::BusyResponses);
    let message = Outgoing::error(
        id,
        RpcError::new(
            error_codes::SERVER_BUSY,
            "the server is busy; retry the request",
        ),
    );
    match outgoing.send_response(message) {
        Ok(()) => {}
        Err(SendError::Full) => {
            increment(Counter::TransportFailures);
            logger.error("outgoing queue overflow while answering a busy request");
            let _ = sender.try_control(Event::OutgoingOverflow {
                reason: "the outgoing queue overflowed while answering a busy request".to_owned(),
            });
        }
        Err(SendError::Closed) => logger.debug("the client channel closed before a busy reply"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParamsTextDocument {
    text_document: ParamsDocumentUri,
}

#[derive(Deserialize)]
struct ParamsDocumentUri {
    uri: String,
}

/// Extracts only the document URI from document-sync params.
///
/// Failure returns `None`; the server then desynchronizes every open document
/// and warns the client because it cannot identify which one was dropped.
pub(crate) fn extract_document_uri(params: Option<&RawValue>) -> Option<String> {
    let params = params?;
    let extracted: ParamsTextDocument = serde_json::from_str(params.get()).ok()?;
    if extracted.text_document.uri.is_empty() {
        None
    } else {
        Some(extracted.text_document.uri)
    }
}

/// Starts the stdout writer thread.
pub(crate) fn spawn_writer(
    receiver: OutgoingReceiver,
    sender: EventSender,
    logger: Logger,
) -> io::Result<JoinHandle<()>> {
    let thread_logger = logger.clone();
    thread::Builder::new()
        .name("seal-lsp-writer".to_owned())
        .spawn(move || {
            let stdout = io::stdout();
            let writer = io::BufWriter::new(stdout.lock());
            run_writer(receiver, writer, sender, &thread_logger);
        })
}

/// Runs the writer loop over any output stream.
pub(crate) fn run_writer<W: Write>(
    receiver: OutgoingReceiver,
    writer: W,
    sender: EventSender,
    logger: &Logger,
) {
    let mut frames = FrameWriter::new(writer);
    while let Some(message) = receiver.recv() {
        match frames.write(&message) {
            Ok(bytes) => receiver.record_written(bytes),
            Err(error) => {
                increment(Counter::TransportFailures);
                let reason = format!("writing to the client failed: {error}");
                logger.error(reason.clone());
                let _ = sender.try_control(Event::TransportFailure { reason });
                return;
            }
        }
    }
}

/// Joins a thread within a deadline, detaching it when it does not finish.
pub(crate) fn join_bounded(handle: JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    handle.join().is_ok()
}

/// Updates the ingress gauges from the mailbox accounting.
pub(crate) fn publish_ingress_gauges(stats: &[LaneStats]) {
    let messages: usize = stats.iter().map(|lane| lane.messages).sum();
    let bytes: usize = stats.iter().map(|lane| lane.bytes).sum();
    set_gauge(Gauge::QueueIngressMessages, messages as u64);
    set_gauge(Gauge::QueueIngressBytes, bytes as u64);
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Duration;

    use seal_lsp_rpc::outgoing::{OutgoingLimits, OutgoingQueue};
    use seal_lsp_rpc::queue::Limits;
    use seal_lsp_rpc::{Incoming, Outgoing, RequestId, ResponseBody};
    use serde_json::json;

    use super::{
        EventMailbox, EventReceiver, TransportLimits, admit_incoming, extract_document_uri,
        run_reader, run_writer,
    };
    use crate::logging::{Level, Logger};
    use crate::server::Event;

    fn small_limits() -> TransportLimits {
        TransportLimits {
            control: Limits::new(8, 4096),
            internal: Limits::new(8, 4096),
            data: Limits::new(1, 4096),
            outgoing: OutgoingLimits::new(8, 4096),
            outgoing_grace: Duration::from_millis(10),
            join_timeout: Duration::from_millis(100),
        }
    }

    fn harness(
        limits: &TransportLimits,
    ) -> (
        EventReceiver,
        super::EventSender,
        seal_lsp_rpc::outgoing::OutgoingSender,
        seal_lsp_rpc::outgoing::OutgoingReceiver,
    ) {
        let mailbox = EventMailbox::new(limits).expect("lanes");
        let sender = mailbox.sender();
        let receiver = mailbox.receiver();
        let outgoing = OutgoingQueue::new(limits.outgoing);
        (receiver, sender, outgoing.sender(), outgoing.receiver())
    }

    fn request(id: i64, method: &str) -> Incoming {
        Incoming::Request {
            id: RequestId::Number(id),
            method: method.to_owned(),
            params: Some(serde_json::value::to_raw_value(&json!({})).expect("raw")),
        }
    }

    fn sync_change(uri: &str) -> Incoming {
        Incoming::Notification {
            method: "textDocument/didChange".to_owned(),
            params: Some(
                serde_json::value::to_raw_value(&json!({
                    "textDocument": {"uri": uri, "version": 2},
                    "contentChanges": [{"text": "x"}]
                }))
                .expect("raw"),
            ),
        }
    }

    #[test]
    fn an_overflowing_request_receives_server_busy() {
        let limits = small_limits();
        let (events, sender, outgoing, out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        assert!(admit_incoming(
            request(1, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        assert!(admit_incoming(
            request(2, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        let response = out_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("busy reply");
        match response {
            Outgoing::Response {
                body: ResponseBody::Error { error },
                ..
            } => assert_eq!(error.code, seal_lsp_rpc::error_codes::SERVER_BUSY),
            Outgoing::Response { .. } => panic!("expected an error response"),
            _ => panic!("expected a response"),
        }
        assert!(matches!(
            events.recv().expect("queued request"),
            Event::Incoming(_)
        ));
    }

    #[test]
    fn a_dropped_sync_notification_emits_a_uri_only_desync_event() {
        let limits = small_limits();
        let (events, sender, outgoing, _out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        assert!(admit_incoming(
            request(1, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        assert!(admit_incoming(
            sync_change("file:///ws/main.sl"),
            &sender,
            &outgoing,
            &logger
        ));
        let overflow = events.recv().expect("desync event");
        match overflow {
            Event::DroppedSync { uri } => assert_eq!(uri.as_deref(), Some("file:///ws/main.sl")),
            _ => panic!("expected a DroppedSync event"),
        }
        let first = events.recv().expect("data request");
        assert!(matches!(first, Event::Incoming(_)));
    }

    #[test]
    fn uri_extraction_failure_is_distinct_from_an_absent_uri() {
        let missing = serde_json::value::to_raw_value(&json!({"textDocument": {}})).expect("raw");
        assert_eq!(extract_document_uri(Some(&missing)), None);
        assert_eq!(extract_document_uri(None), None);
        let empty =
            serde_json::value::to_raw_value(&json!({"textDocument": {"uri": ""}})).expect("raw");
        assert_eq!(extract_document_uri(Some(&empty)), None);
        let limits = small_limits();
        let (events, sender, outgoing, _out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        assert!(admit_incoming(
            request(1, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        let bad_sync = Incoming::Notification {
            method: "textDocument/didChange".to_owned(),
            params: Some(missing),
        };
        assert!(admit_incoming(bad_sync, &sender, &outgoing, &logger));
        match events.recv().expect("desync event") {
            Event::DroppedSync { uri } => assert_eq!(uri, None),
            _ => panic!("expected a DroppedSync event with an unknown URI"),
        }
    }

    #[test]
    fn control_messages_are_admitted_under_data_pressure() {
        let limits = small_limits();
        let (events, sender, outgoing, _out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        assert!(admit_incoming(
            request(1, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        assert!(admit_incoming(
            request(2, "textDocument/hover"),
            &sender,
            &outgoing,
            &logger
        ));
        let cancel = Incoming::Notification {
            method: "$/cancelRequest".to_owned(),
            params: Some(serde_json::value::to_raw_value(&json!({"id": 1})).expect("raw")),
        };
        assert!(admit_incoming(cancel, &sender, &outgoing, &logger));
        let first = events.recv().expect("control event first");
        assert!(
            matches!(first, Event::Incoming(Incoming::Notification { method, .. }) if method == "$/cancelRequest")
        );
        let second = events.recv().expect("data event second");
        assert!(matches!(
            second,
            Event::Incoming(Incoming::Request {
                id: RequestId::Number(1),
                ..
            })
        ));
    }

    #[test]
    fn reader_framing_failure_emits_reader_closed() {
        let limits = small_limits();
        let (events, sender, outgoing, _out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        run_reader(
            Cursor::new(b"not a header\r\n\r\n{}".to_vec()),
            sender,
            outgoing,
            &logger,
        );
        assert!(matches!(
            events.recv().expect("reader closed"),
            Event::ReaderClosed
        ));
    }

    #[test]
    fn writer_failure_emits_transport_failure() {
        struct Failing;
        impl std::io::Write for Failing {
            fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "client vanished",
                ))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let limits = small_limits();
        let (events, sender, outgoing, out_receiver) = harness(&limits);
        let logger = Logger::new(None, Level::Off);
        let writer = std::thread::spawn(move || run_writer(out_receiver, Failing, sender, &logger));
        outgoing
            .send_response(Outgoing::error(
                RequestId::Number(1),
                seal_lsp_rpc::RpcError::new(-32603, "x"),
            ))
            .expect("queued");
        let event = events
            .recv_timeout(Duration::from_secs(1))
            .expect("failure event");
        assert!(matches!(event, Event::TransportFailure { .. }));
        writer.join().expect("writer joined");
    }
}
