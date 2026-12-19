//! Prepared protocol messages and the off-dispatcher serialization actor.
//!
//! Feature workers convert and serialize their payloads before sending an
//! outcome to the dispatcher. The dispatcher only validates the freshness stamp
//! and enqueues the prepared message. Small control replies and notifications
//! go through a bounded serialization actor, so the main loop never serializes
//! JSON bodies.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use seal_ide::{CancellationToken, Cancelled};
use seal_lsp_rpc::outgoing::{OutgoingSender, ReplaceableSend};
use seal_lsp_rpc::queue::SendError;
use seal_lsp_rpc::{Outgoing, RequestId, RpcError, error_codes};
use seal_metrics::{Counter, Stage, Timer, add, increment};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::logging::Logger;
use crate::server::Event;
use crate::transport::{EventSender, join_bounded};

/// A serialized message ready to enter the outgoing queue.
pub(crate) struct PreparedMessage {
    /// The protocol message carrying a raw body.
    pub(crate) outgoing: Outgoing,
    /// The coalescing key for replaceable notifications and server requests.
    pub(crate) key: Option<String>,
}

impl PreparedMessage {
    /// Serializes a successful result response.
    pub(crate) fn result(id: RequestId, value: impl Serialize) -> Result<Self, serde_json::Error> {
        let outgoing = {
            let _serialization = Timer::start(Stage::Serialization);
            seal_cancel::checkpoint();
            Outgoing::result(id, value)?
        };
        Ok(Self::from_outgoing(outgoing))
    }

    /// Validates a hand-written result body and wraps it for the wire.
    pub(crate) fn raw_result_json(id: RequestId, json: String) -> Result<Self, serde_json::Error> {
        let _serialization = Timer::start(Stage::Serialization);
        seal_cancel::checkpoint();
        let raw = RawValue::from_string(json)?;
        Ok(Self::raw_result(id, raw))
    }

    /// Wraps an already serialized result body.
    pub(crate) fn raw_result(id: RequestId, result: Box<RawValue>) -> Self {
        Self::from_outgoing(Outgoing::Response {
            jsonrpc: "2.0",
            id,
            body: seal_lsp_rpc::ResponseBody::Result { result },
        })
    }

    /// Serializes a notification.
    pub(crate) fn notification(
        method: impl Into<String>,
        params: impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        let outgoing = {
            let _serialization = Timer::start(Stage::Serialization);
            seal_cancel::checkpoint();
            Outgoing::notification(method, params)?
        };
        Ok(Self::from_outgoing(outgoing))
    }

    /// Wraps already serialized notification params.
    #[cfg(test)]
    pub(crate) fn raw_notification(method: impl Into<String>, params: Box<RawValue>) -> Self {
        Self::from_outgoing(Outgoing::Notification {
            jsonrpc: "2.0",
            method: method.into(),
            params,
        })
    }

    /// Serializes a server-originated request.
    pub(crate) fn request(
        id: RequestId,
        method: impl Into<String>,
        params: impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        let outgoing = {
            let _serialization = Timer::start(Stage::Serialization);
            Outgoing::request(id, method, params)?
        };
        Ok(Self::from_outgoing(outgoing))
    }

    /// Builds an error response without serializing a result body.
    pub(crate) fn error(id: RequestId, error: RpcError) -> Self {
        Self::from_outgoing(Outgoing::error(id, error))
    }

    /// Builds the common `null` result response.
    pub(crate) fn null_result(id: RequestId) -> Self {
        Self::raw_result(id, static_raw("null"))
    }

    /// Builds an empty array result response.
    pub(crate) fn empty_array_result(id: RequestId) -> Self {
        Self::raw_result(id, static_raw("[]"))
    }

    fn from_outgoing(outgoing: Outgoing) -> Self {
        let key = match &outgoing {
            Outgoing::Response { .. } => None,
            Outgoing::Notification { method, params, .. } => notification_key(method, params.get()),
            Outgoing::Request { method, .. } => server_request_key(method),
        };
        let bytes = estimated_bytes(&outgoing);
        increment(Counter::PreparedMessages);
        add(Counter::SerializationBytes, bytes as u64);
        Self { outgoing, key }
    }
}

/// Returns a static JSON body parsed once; the clone copies only the raw text.
pub(crate) fn static_raw(json: &'static str) -> Box<RawValue> {
    static NULL: std::sync::OnceLock<Box<RawValue>> = std::sync::OnceLock::new();
    static EMPTY_ARRAY: std::sync::OnceLock<Box<RawValue>> = std::sync::OnceLock::new();
    static EMPTY_OBJECT: std::sync::OnceLock<Box<RawValue>> = std::sync::OnceLock::new();
    let slot = match json {
        "null" => &NULL,
        "[]" => &EMPTY_ARRAY,
        "{}" => &EMPTY_OBJECT,
        _ => {
            return RawValue::from_string(json.to_owned()).expect("a static JSON literal");
        }
    };
    slot.get_or_init(|| RawValue::from_string(json.to_owned()).expect("a static JSON literal"))
        .clone()
}

/// The outcome of one worker task before the dispatcher gate.
pub(crate) enum PreparedOutcome {
    /// The body is serialized and ready to enqueue.
    Ready(Box<PreparedMessage>),
    /// The feature returned a cancellation outcome.
    Cancelled(Cancelled),
    /// The worker-side freshness check saw a state change before serializing.
    Stale,
    /// Serialization failed; the dispatcher answers with an internal error.
    Failed(String),
}

impl PreparedOutcome {
    /// Creates a ready outcome from a serialized message.
    pub(crate) fn ready(message: PreparedMessage) -> Self {
        Self::Ready(Box::new(message))
    }

    /// Creates a failed outcome for a serialization error.
    pub(crate) fn failed(error: impl std::fmt::Display) -> Self {
        Self::Failed(error.to_string())
    }

    /// Returns whether the outcome carries a prepared message.
    pub(crate) fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }
}

/// The worker-side freshness pre-gate.
///
/// It runs immediately before conversion/serialization and again after the
/// final result is built. The dispatcher still runs the authoritative stamp
/// gate before enqueuing the prepared message.
#[derive(Clone)]
pub(crate) struct WorkerFreshness {
    epoch: Arc<AtomicU64>,
    captured: u64,
}

impl WorkerFreshness {
    /// Captures the current shared epoch.
    pub(crate) fn capture(epoch: &Arc<AtomicU64>) -> Self {
        Self {
            captured: epoch.load(Ordering::Acquire),
            epoch: Arc::clone(epoch),
        }
    }

    /// Checks cancellation, deadlines, and whether the freshness epoch moved.
    pub(crate) fn check(&self, token: &CancellationToken) -> Result<(), PreparedOutcome> {
        if let Some(reason) = token.reason() {
            return Err(PreparedOutcome::Cancelled(reason));
        }
        if self.epoch.load(Ordering::Acquire) != self.captured {
            return Err(PreparedOutcome::Stale);
        }
        Ok(())
    }
}

/// A bounded actor that serializes small control responses and notifications.
pub(crate) struct SerializationWorker {
    sender: Mutex<Option<SyncSender<SerializationJob>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

type JobFn = Box<dyn FnOnce() -> Result<PreparedMessage, serde_json::Error> + Send>;

struct SerializationJob {
    failure_target: FailureTarget,
    run: JobFn,
}

enum FailureTarget {
    Request(RequestId),
    Notification(String),
    ServerRequest(String),
}

impl SerializationWorker {
    /// Starts the serialization actor.
    pub(crate) fn new(
        outgoing: OutgoingSender,
        events: EventSender,
        logger: Logger,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<SerializationJob>(256);
        let thread_logger = logger.clone();
        let thread = thread::Builder::new()
            .name("seal-lsp-serializer".to_owned())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    run_job(job, &outgoing, &events, &thread_logger);
                }
            })?;
        Ok(Self {
            sender: Mutex::new(Some(sender)),
            thread: Mutex::new(Some(thread)),
        })
    }

    /// Queues a result response for serialization.
    ///
    /// Returns `false` when the bounded serialization queue is full; the
    /// caller answers the request with a protocol error.
    pub(crate) fn response(&self, id: RequestId, value: impl Serialize + Send + 'static) -> bool {
        let response_id = id.clone();
        let failure_id = id;
        self.submit(SerializationJob {
            failure_target: FailureTarget::Request(failure_id),
            run: Box::new(move || PreparedMessage::result(response_id, value)),
        })
    }

    /// Queues a notification for serialization.
    pub(crate) fn notification(
        &self,
        method: impl Into<String> + Send + 'static,
        params: impl Serialize + Send + 'static,
    ) -> bool {
        let method = method.into();
        let failure_method = method.clone();
        self.submit(SerializationJob {
            failure_target: FailureTarget::Notification(failure_method),
            run: Box::new(move || PreparedMessage::notification(method, params)),
        })
    }

    /// Queues a server-originated request for serialization.
    pub(crate) fn request(
        &self,
        id: RequestId,
        method: impl Into<String> + Send + 'static,
        params: impl Serialize + Send + 'static,
    ) -> bool {
        let request_id = id;
        let method = method.into();
        let failure_method = method.clone();
        self.submit(SerializationJob {
            failure_target: FailureTarget::ServerRequest(failure_method),
            run: Box::new(move || PreparedMessage::request(request_id, method, params)),
        })
    }

    fn submit(&self, job: SerializationJob) -> bool {
        let guard = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(sender) = guard.as_ref() else {
            return false;
        };
        match sender.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Closes the queue, drains queued jobs, and joins the actor within `timeout`.
    pub(crate) fn shutdown(&self, timeout: Duration) -> bool {
        {
            let mut guard = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
            guard.take();
        }
        let thread = {
            let mut guard = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
            guard.take()
        };
        match thread {
            Some(thread) => join_bounded(thread, timeout),
            None => true,
        }
    }
}

impl Drop for SerializationWorker {
    fn drop(&mut self) {
        let _ = self.shutdown(Duration::from_millis(100));
    }
}

fn run_job(
    job: SerializationJob,
    outgoing: &OutgoingSender,
    events: &EventSender,
    logger: &Logger,
) {
    match (job.run)() {
        Ok(message) => enqueue_prepared(outgoing, events, logger, message),
        Err(error) => {
            increment(Counter::PreparationFailures);
            logger.error(format!("could not serialize an outgoing message: {error}"));
            match job.failure_target {
                FailureTarget::Request(id) => {
                    let error = PreparedMessage::error(
                        id,
                        RpcError::new(error_codes::INTERNAL_ERROR, "internal error"),
                    );
                    enqueue_prepared(outgoing, events, logger, error);
                }
                FailureTarget::Notification(method) | FailureTarget::ServerRequest(method) => {
                    increment(Counter::DroppedNotifications);
                    logger.debug(format!(
                        "dropping `{method}` because serialization failed: {error}"
                    ));
                }
            }
        }
    }
}

/// Enqueues one prepared message, applying the transport overflow policy.
pub(crate) fn enqueue_prepared(
    outgoing: &OutgoingSender,
    events: &EventSender,
    logger: &Logger,
    message: PreparedMessage,
) {
    let PreparedMessage {
        outgoing: wire,
        key,
    } = message;
    match wire {
        Outgoing::Response { .. } => match outgoing.send_response(wire) {
            Ok(()) => {}
            Err(SendError::Full) => {
                increment(Counter::TransportFailures);
                let reason = "the outgoing queue overflowed while sending a response".to_owned();
                logger.error(reason.clone());
                let _ = events.try_control(Event::OutgoingOverflow { reason });
            }
            Err(SendError::Closed) => {
                increment(Counter::DroppedResults);
                logger.debug("the client channel is closed");
            }
        },
        Outgoing::Notification { .. } | Outgoing::Request { .. } => {
            let replaceable_key = key.or_else(|| match &wire {
                Outgoing::Notification { method, params, .. } => {
                    notification_key(method, params.get())
                }
                Outgoing::Request { method, .. } => server_request_key(method),
                Outgoing::Response { .. } => None,
            });
            match outgoing.send_replaceable(replaceable_key, wire) {
                ReplaceableSend::Sent | ReplaceableSend::Coalesced => {}
                ReplaceableSend::Dropped => {
                    logger.debug("dropping a notification because the outgoing queue is full");
                }
                ReplaceableSend::Closed => {
                    increment(Counter::DroppedResults);
                    logger.debug("the client channel is closed");
                }
            }
        }
    }
}

/// Returns the coalescing key of a replaceable notification, if any.
pub(crate) fn notification_key(method: &str, params: &str) -> Option<String> {
    match method {
        "textDocument/publishDiagnostics" => {
            #[derive(serde::Deserialize)]
            struct DiagnosticUri {
                uri: String,
            }
            serde_json::from_str::<DiagnosticUri>(params)
                .ok()
                .map(|payload| format!("diagnostics:{}", payload.uri))
        }
        "seal/checkStatus" => Some("checkStatus".to_owned()),
        "window/logMessage" => Some("logMessage".to_owned()),
        "$/progress" => {
            #[derive(serde::Deserialize)]
            struct ProgressToken {
                token: serde_json::Value,
            }
            serde_json::from_str::<ProgressToken>(params)
                .ok()
                .map(|progress| format!("progress:{}", progress.token))
        }
        _ => None,
    }
}

/// Returns the coalescing key of a replaceable server request.
pub(crate) fn server_request_key(method: &str) -> Option<String> {
    matches!(
        method,
        "workspace/diagnostic/refresh" | "workspace/inlayHint/refresh"
    )
    .then(|| format!("request:{method}"))
}

fn value_bytes(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Null => 4,
        serde_json::Value::Bool(_) => 5,
        serde_json::Value::Number(number) => number.to_string().len(),
        serde_json::Value::String(text) => text.len() + 2,
        serde_json::Value::Array(items) => {
            2 + items.iter().map(value_bytes).sum::<usize>() + items.len()
        }
        serde_json::Value::Object(entries) => {
            2 + entries
                .iter()
                .map(|(key, value)| key.len() + 3 + value_bytes(value))
                .sum::<usize>()
        }
    }
}

fn estimated_bytes(message: &Outgoing) -> usize {
    match message {
        Outgoing::Response { id, body, .. } => {
            let id_bytes = match id {
                RequestId::Number(_) => 20,
                RequestId::String(text) => text.len() + 2,
            };
            let body_bytes = match body {
                seal_lsp_rpc::ResponseBody::Result { result } => result.get().len(),
                seal_lsp_rpc::ResponseBody::Error { error } => {
                    80 + error.message.len() + error.data.as_ref().map_or(0, value_bytes)
                }
            };
            64 + id_bytes + body_bytes
        }
        Outgoing::Notification { method, params, .. } => 48 + method.len() + params.get().len(),
        Outgoing::Request {
            id, method, params, ..
        } => {
            let id_bytes = match id {
                RequestId::Number(_) => 20,
                RequestId::String(text) => text.len() + 2,
            };
            64 + id_bytes + method.len() + params.get().len()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use seal_ide::{CancellationToken, Cancelled};
    use seal_lsp_rpc::outgoing::{OutgoingLimits, OutgoingQueue};
    use seal_lsp_rpc::{Outgoing, RequestId, ResponseBody, error_codes};
    use seal_metrics::{Counter, snapshot};
    use serde::Serialize;

    use super::{PreparedMessage, PreparedOutcome, WorkerFreshness, notification_key, static_raw};
    use crate::logging::{Level, Logger};
    use crate::transport::{EventMailbox, TransportLimits};

    struct Failing;

    impl Serialize for Failing {
        fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("injected serialization failure"))
        }
    }

    #[test]
    fn prepared_result_keeps_raw_bytes_without_reencoding() {
        let message = PreparedMessage::result(RequestId::Number(7), "payload").expect("serializes");
        let raw = match &message.outgoing {
            Outgoing::Response {
                body: ResponseBody::Result { result },
                ..
            } => result.get().to_owned(),
            _ => panic!("expected a result response"),
        };
        assert_eq!(raw, "\"payload\"");
        assert_eq!(message.key, None);
    }

    #[test]
    fn serialization_failure_is_reported_as_failure() {
        let error = match PreparedMessage::result(RequestId::Number(1), Failing) {
            Err(error) => error,
            Ok(_) => panic!("the injected serializer must fail"),
        };
        assert!(error.to_string().contains("injected serialization failure"));
        let failure = PreparedOutcome::failed(error);
        assert!(matches!(failure, PreparedOutcome::Failed(_)));
    }

    #[test]
    fn notification_keys_coalesce_by_uri_and_method() {
        assert_eq!(
            notification_key(
                "textDocument/publishDiagnostics",
                r#"{"uri":"file:///ws/main.sl","diagnostics":[]}"#
            ),
            Some("diagnostics:file:///ws/main.sl".to_owned())
        );
        assert_eq!(
            notification_key("seal/checkStatus", "{}"),
            Some("checkStatus".to_owned())
        );
        assert_eq!(
            notification_key("$/progress", r#"{"token":"build"}"#),
            Some("progress:\"build\"".to_owned())
        );
        assert_eq!(notification_key("window/showMessage", "{}"), None);
    }

    #[test]
    fn worker_freshness_checks_cancel_and_epoch_before_serializing() {
        let epoch = Arc::new(AtomicU64::new(3));
        let freshness = WorkerFreshness::capture(&epoch);
        let token = CancellationToken::new();
        assert!(freshness.check(&token).is_ok());

        epoch.store(4, Ordering::Release);
        assert!(matches!(
            freshness.check(&token),
            Err(PreparedOutcome::Stale)
        ));

        let epoch = Arc::new(AtomicU64::new(1));
        let freshness = WorkerFreshness::capture(&epoch);
        let token = CancellationToken::new();
        token.cancel();
        assert!(matches!(
            freshness.check(&token),
            Err(PreparedOutcome::Cancelled(Cancelled::Requested))
        ));

        let stale = CancellationToken::new();
        stale.mark_stale();
        assert!(matches!(
            freshness.check(&stale),
            Err(PreparedOutcome::Cancelled(Cancelled::Stale))
        ));

        let expired = CancellationToken::new().with_deadline(Duration::ZERO);
        assert!(matches!(
            freshness.check(&expired),
            Err(PreparedOutcome::Cancelled(Cancelled::Deadline))
        ));
    }

    #[test]
    fn prepared_enqueue_counts_messages_and_bytes() {
        let limits = TransportLimits::default();
        let mailbox = EventMailbox::new(&limits).expect("lanes");
        let events = mailbox.sender();
        let _events_receiver = mailbox.receiver();
        let outgoing = OutgoingQueue::new(OutgoingLimits::new(4, 4096));
        let sender = outgoing.sender();
        let receiver = outgoing.receiver();
        let logger = Logger::new(None, Level::Off);

        let before = snapshot().counter(Counter::PreparedMessages);
        let message =
            PreparedMessage::raw_notification("seal/checkStatus", static_raw("{\"running\":true}"));
        super::enqueue_prepared(&sender, &events, &logger, message);
        let received = receiver
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("queued");
        match received {
            Outgoing::Notification { method, params, .. } => {
                assert_eq!(method, "seal/checkStatus");
                assert_eq!(params.get(), "{\"running\":true}");
            }
            _ => panic!("expected a notification"),
        }
        assert!(snapshot().counter(Counter::PreparedMessages) > before);
    }

    #[test]
    fn error_responses_use_the_protocol_error_body() {
        let error = PreparedMessage::error(
            RequestId::Number(2),
            seal_lsp_rpc::RpcError::new(error_codes::INTERNAL_ERROR, "internal error"),
        );
        match error.outgoing {
            Outgoing::Response {
                body: ResponseBody::Error { error },
                ..
            } => assert_eq!(error.code, error_codes::INTERNAL_ERROR),
            _ => panic!("expected an error response"),
        }
    }
}
