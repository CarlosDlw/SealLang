//! Bounded outgoing queue with replaceable-notification coalescing.
//!
//! Responses and server-originated requests are uncoalescible and take
//! priority over notifications. Replaceable notifications with the same key
//! keep only the latest value. Part of the budget is reserved for responses,
//! so a stream of diagnostics cannot consume the capacity a reply needs.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use seal_metrics::{Counter, Gauge, increment, set_gauge};

use crate::queue::RecvTimeoutError;
use crate::queue::SendError;
use crate::{Outgoing, ResponseBody};

/// The limits of the outgoing queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutgoingLimits {
    /// The largest number of queued messages.
    pub max_messages: usize,
    /// The largest accounted size of queued messages in bytes.
    pub max_bytes: usize,
}

impl OutgoingLimits {
    /// Builds outgoing limits.
    pub const fn new(max_messages: usize, max_bytes: usize) -> Self {
        Self {
            max_messages,
            max_bytes,
        }
    }
}

/// The result of queuing a replaceable notification or server request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceableSend {
    /// The message was queued.
    Sent,
    /// An older message with the same key was replaced.
    Coalesced,
    /// The queue had no room; the message was dropped.
    Dropped,
    /// The writer is gone.
    Closed,
}

/// The accounting of the outgoing queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutgoingStats {
    /// Messages currently queued.
    pub messages: usize,
    /// Accounted bytes currently queued.
    pub bytes: usize,
    /// Highest queued message count seen.
    pub peak_messages: usize,
    /// Highest accounted queued bytes seen.
    pub peak_bytes: usize,
    /// Replaceable messages replaced by a newer value.
    pub coalesced: u64,
    /// Notifications dropped because the queue was full or closed.
    pub dropped: u64,
    /// Messages handed to the writer.
    pub written_messages: u64,
    /// Wire bytes written by the writer.
    pub written_bytes: u64,
}

struct Queued {
    message: Outgoing,
    bytes: usize,
    key: Option<String>,
}

struct State {
    responses: VecDeque<Queued>,
    notifications: VecDeque<Queued>,
    messages: usize,
    bytes: usize,
    notification_messages: usize,
    notification_bytes: usize,
    peak_messages: usize,
    peak_bytes: usize,
    coalesced: u64,
    dropped: u64,
    written_messages: u64,
    written_bytes: u64,
    closed: bool,
}

struct Shared {
    limits: OutgoingLimits,
    state: Mutex<State>,
    ready: Condvar,
    space: Condvar,
}

/// A bounded queue from the server to the writer actor.
pub struct OutgoingQueue {
    shared: Arc<Shared>,
}

impl OutgoingQueue {
    /// Creates a queue with the given limits.
    pub fn new(limits: OutgoingLimits) -> Self {
        Self {
            shared: Arc::new(Shared {
                limits,
                state: Mutex::new(State {
                    responses: VecDeque::new(),
                    notifications: VecDeque::new(),
                    messages: 0,
                    bytes: 0,
                    notification_messages: 0,
                    notification_bytes: 0,
                    peak_messages: 0,
                    peak_bytes: 0,
                    coalesced: 0,
                    dropped: 0,
                    written_messages: 0,
                    written_bytes: 0,
                    closed: false,
                }),
                ready: Condvar::new(),
                space: Condvar::new(),
            }),
        }
    }

    /// Creates a sender handle.
    pub fn sender(&self) -> OutgoingSender {
        OutgoingSender {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Creates the single receiver handle.
    pub fn receiver(&self) -> OutgoingReceiver {
        OutgoingReceiver {
            shared: Arc::clone(&self.shared),
        }
    }
}

/// The sending side of the outgoing queue.
#[derive(Clone)]
pub struct OutgoingSender {
    shared: Arc<Shared>,
}

impl OutgoingSender {
    /// Queues a response without blocking.
    ///
    /// Responses are never coalesced. `Err(SendError::Full)` tells the server
    /// that the connection cannot accept an uncoalescible message and must
    /// start its bounded hard-close path.
    pub fn send_response(&self, message: Outgoing) -> Result<(), SendError> {
        let bytes = estimated_bytes(&message);
        let mut state = lock(&self.shared);
        if state.closed {
            return Err(SendError::Closed);
        }
        if bytes > self.shared.limits.max_bytes
            || state.messages >= self.shared.limits.max_messages
            || state.bytes.saturating_add(bytes) > self.shared.limits.max_bytes
        {
            return Err(SendError::Full);
        }
        state.responses.push_back(Queued {
            message,
            bytes,
            key: None,
        });
        state.messages += 1;
        state.bytes += bytes;
        state.peak_messages = state.peak_messages.max(state.messages);
        state.peak_bytes = state.peak_bytes.max(state.bytes);
        publish_gauges(&state);
        drop(state);
        self.shared.ready.notify_one();
        Ok(())
    }

    /// Queues a replaceable message.
    ///
    /// When `key` is `Some`, an older queued message with the same key is
    /// removed first so the latest value wins. `None` queues a notification
    /// that cannot be replaced; if the queue is full it is dropped and counted.
    pub fn send_replaceable(&self, key: Option<String>, message: Outgoing) -> ReplaceableSend {
        let bytes = estimated_bytes(&message);
        let mut state = lock(&self.shared);
        if state.closed {
            return ReplaceableSend::Closed;
        }
        let mut coalesced = false;
        if let Some(key) = &key {
            if let Some(position) = state
                .notifications
                .iter()
                .position(|queued| queued.key.as_deref() == Some(key.as_str()))
            {
                if let Some(old) = state.notifications.remove(position) {
                    state.messages = state.messages.saturating_sub(1);
                    state.bytes = state.bytes.saturating_sub(old.bytes);
                    state.notification_messages = state.notification_messages.saturating_sub(1);
                    state.notification_bytes = state.notification_bytes.saturating_sub(old.bytes);
                    coalesced = true;
                }
            }
        }
        let max_notification_messages = notification_cap(self.shared.limits.max_messages);
        let max_notification_bytes = notification_cap(self.shared.limits.max_bytes);
        let fits = bytes <= max_notification_bytes
            && state.notification_messages < max_notification_messages
            && state.notification_bytes.saturating_add(bytes) <= max_notification_bytes
            && state.messages < self.shared.limits.max_messages
            && state.bytes.saturating_add(bytes) <= self.shared.limits.max_bytes;
        if !fits {
            state.dropped += 1;
            if coalesced {
                state.coalesced += 1;
            }
            publish_gauges(&state);
            drop(state);
            increment(Counter::DroppedNotifications);
            if coalesced {
                increment(Counter::CoalescedNotifications);
            }
            return ReplaceableSend::Dropped;
        }
        state.notifications.push_back(Queued {
            message,
            bytes,
            key,
        });
        state.messages += 1;
        state.bytes += bytes;
        state.notification_messages += 1;
        state.notification_bytes += bytes;
        state.peak_messages = state.peak_messages.max(state.messages);
        state.peak_bytes = state.peak_bytes.max(state.bytes);
        if coalesced {
            state.coalesced += 1;
        }
        publish_gauges(&state);
        drop(state);
        if coalesced {
            increment(Counter::CoalescedNotifications);
        }
        self.shared.ready.notify_one();
        if coalesced {
            ReplaceableSend::Coalesced
        } else {
            ReplaceableSend::Sent
        }
    }

    /// Returns the queue accounting.
    pub fn stats(&self) -> OutgoingStats {
        stats(&lock(&self.shared))
    }

    /// Closes the queue after its current contents drain.
    pub fn close(&self) {
        let mut state = lock(&self.shared);
        state.closed = true;
        drop(state);
        self.shared.ready.notify_all();
        self.shared.space.notify_all();
    }
}

/// The receiving side of the outgoing queue.
pub struct OutgoingReceiver {
    shared: Arc<Shared>,
}

impl OutgoingReceiver {
    /// Receives the next message, responses before notifications.
    ///
    /// Returns `None` once the queue is closed and empty.
    pub fn recv(&self) -> Option<Outgoing> {
        let mut state = lock(&self.shared);
        loop {
            if let Some(queued) = pop(&mut state) {
                publish_gauges(&state);
                drop(state);
                self.shared.space.notify_one();
                return Some(queued.message);
            }
            if state.closed {
                return None;
            }
            state = self
                .shared
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Receives with a timeout; used by tests and bounded drain paths.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Outgoing, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared);
        loop {
            if let Some(queued) = pop(&mut state) {
                publish_gauges(&state);
                drop(state);
                self.shared.space.notify_one();
                return Ok(queued.message);
            }
            if state.closed {
                return Err(RecvTimeoutError::Closed);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(RecvTimeoutError::Timeout);
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .shared
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    /// Records one completed frame write.
    pub fn record_written(&self, bytes: usize) {
        let mut state = lock(&self.shared);
        state.written_messages += 1;
        state.written_bytes = state.written_bytes.saturating_add(bytes as u64);
    }

    /// Returns the queue accounting.
    pub fn stats(&self) -> OutgoingStats {
        stats(&lock(&self.shared))
    }

    /// Closes the queue and wakes waiters.
    pub fn close(&self) {
        let mut state = lock(&self.shared);
        state.closed = true;
        drop(state);
        self.shared.ready.notify_all();
        self.shared.space.notify_all();
    }
}

impl Drop for OutgoingReceiver {
    fn drop(&mut self) {
        self.close();
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pop(state: &mut State) -> Option<Queued> {
    if let Some(queued) = state.responses.pop_front() {
        state.messages = state.messages.saturating_sub(1);
        state.bytes = state.bytes.saturating_sub(queued.bytes);
        return Some(queued);
    }
    if let Some(queued) = state.notifications.pop_front() {
        state.messages = state.messages.saturating_sub(1);
        state.bytes = state.bytes.saturating_sub(queued.bytes);
        state.notification_messages = state.notification_messages.saturating_sub(1);
        state.notification_bytes = state.notification_bytes.saturating_sub(queued.bytes);
        return Some(queued);
    }
    None
}

fn notification_cap(limit: usize) -> usize {
    (limit / 2).max(1).min(limit)
}

fn stats(state: &State) -> OutgoingStats {
    OutgoingStats {
        messages: state.messages,
        bytes: state.bytes,
        peak_messages: state.peak_messages,
        peak_bytes: state.peak_bytes,
        coalesced: state.coalesced,
        dropped: state.dropped,
        written_messages: state.written_messages,
        written_bytes: state.written_bytes,
    }
}

fn publish_gauges(state: &State) {
    set_gauge(Gauge::QueueOutgoingMessages, state.messages as u64);
    set_gauge(Gauge::QueueOutgoingBytes, state.bytes as u64);
}

/// Estimates the wire size of one outgoing message, including the envelope.
///
/// The estimate covers the raw JSON payload plus fixed envelope overhead and
/// identifier bytes; exact framing is produced later by the writer.
pub fn estimated_bytes(message: &Outgoing) -> usize {
    match message {
        Outgoing::Response { id, body, .. } => {
            let prefix = 48 + id_bytes(id);
            match body {
                ResponseBody::Result { result } => prefix + result.get().len(),
                ResponseBody::Error { error } => prefix + error_bytes(error),
            }
        }
        Outgoing::Notification { method, params, .. } => 48 + method.len() + params.get().len(),
        Outgoing::Request {
            id, method, params, ..
        } => 64 + id_bytes(id) + method.len() + params.get().len(),
    }
}

fn id_bytes(id: &crate::RequestId) -> usize {
    match id {
        crate::RequestId::Number(_) => 20,
        crate::RequestId::String(text) => text.len() + 2,
    }
}

fn error_bytes(error: &crate::RpcError) -> usize {
    let data = error
        .data
        .as_ref()
        .map_or(0, |value| value.to_string().len());
    error.message.len() + data + 64
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use seal_metrics::{Counter, snapshot};

    use super::{OutgoingLimits, OutgoingQueue, ReplaceableSend, estimated_bytes};
    use crate::queue::{RecvTimeoutError, SendError};
    use crate::{Outgoing, RequestId, RpcError};

    fn response(id: i64, body: &str) -> Outgoing {
        Outgoing::Response {
            jsonrpc: "2.0",
            id: RequestId::Number(id),
            body: crate::ResponseBody::Result {
                result: serde_json::value::to_raw_value(&body).expect("raw"),
            },
        }
    }

    fn notification(id: i64) -> Outgoing {
        Outgoing::notification("seal/checkStatus", serde_json::json!({ "id": id }))
            .expect("notification")
    }

    #[test]
    fn responses_are_prioritized_and_count_and_byte_limits_hold() {
        let queue = OutgoingQueue::new(OutgoingLimits::new(4, 1024));
        let sender = queue.sender();
        let receiver = queue.receiver();
        assert_eq!(sender.send_response(response(1, "a")), Ok(()));
        assert_eq!(
            sender.send_replaceable(Some("status".into()), notification(1)),
            ReplaceableSend::Sent
        );
        assert_received(&receiver, &response(1, "a"));
        assert_received(&receiver, &notification(1));
        let queue = OutgoingQueue::new(OutgoingLimits::new(1, 1024));
        let sender = queue.sender();
        let receiver = queue.receiver();
        sender.send_response(response(1, "a")).expect("first fits");
        assert_eq!(sender.send_response(response(2, "b")), Err(SendError::Full));
        drop(receiver);
        assert_eq!(
            sender.send_response(response(3, "c")),
            Err(SendError::Closed)
        );
    }

    #[test]
    fn latest_wins_coalescing_replaces_the_queued_notification() {
        let queue = OutgoingQueue::new(OutgoingLimits::new(8, 4096));
        let sender = queue.sender();
        let receiver = queue.receiver();
        assert_eq!(
            sender.send_replaceable(Some("publish".into()), notification(1)),
            ReplaceableSend::Sent
        );
        assert_eq!(
            sender.send_replaceable(Some("publish".into()), notification(2)),
            ReplaceableSend::Coalesced
        );
        assert_eq!(
            sender.send_replaceable(Some("other".into()), notification(3)),
            ReplaceableSend::Sent
        );
        assert_eq!(receiver.stats().messages, 2);
        assert_eq!(receiver.stats().coalesced, 1);
        assert_received(&receiver, &notification(2));
        assert_received(&receiver, &notification(3));
    }

    #[test]
    fn a_full_notification_budget_drops_instead_of_blocking_responses() {
        let limits = OutgoingLimits::new(4, 4096);
        let queue = OutgoingQueue::new(limits);
        let sender = queue.sender();
        let receiver = queue.receiver();
        assert_eq!(
            sender.send_replaceable(Some("one".into()), notification(1)),
            ReplaceableSend::Sent
        );
        assert_eq!(
            sender.send_replaceable(Some("two".into()), notification(2)),
            ReplaceableSend::Sent
        );
        assert_eq!(
            sender.send_replaceable(Some("three".into()), notification(3)),
            ReplaceableSend::Dropped
        );
        assert_eq!(sender.send_response(response(1, "a")), Ok(()));
        assert_eq!(sender.send_response(response(2, "b")), Ok(()));
        assert_received(&receiver, &response(1, "a"));
        assert_received(&receiver, &response(2, "b"));
        assert_eq!(receiver.stats().dropped, 1);
    }

    #[test]
    fn an_oversized_replaceable_message_is_dropped_and_counted() {
        let before = snapshot().counter(Counter::DroppedNotifications);
        let queue = OutgoingQueue::new(OutgoingLimits::new(8, 64));
        let sender = queue.sender();
        let receiver = queue.receiver();
        let huge = notification(1);
        assert!(estimated_bytes(&huge) > 64);
        assert_eq!(
            sender.send_replaceable(Some("status".into()), huge),
            ReplaceableSend::Dropped
        );
        assert_eq!(receiver.stats().messages, 0);
        assert!(snapshot().counter(Counter::DroppedNotifications) > before);
    }

    #[test]
    fn writer_accounting_counts_completed_bytes_and_closing_drains() {
        let queue = OutgoingQueue::new(OutgoingLimits::new(4, 1024));
        let sender = queue.sender();
        let receiver = queue.receiver();
        sender.send_response(response(1, "a")).expect("queued");
        let message = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("message");
        receiver.record_written(estimated_bytes(&message));
        sender.close();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_millis(1)),
            Err(RecvTimeoutError::Closed)
        ));
        assert_eq!(receiver.stats().written_messages, 1);
        assert_eq!(
            receiver.stats().written_bytes,
            estimated_bytes(&message) as u64
        );
        assert_eq!(
            sender.send_response(response(2, "b")),
            Err(SendError::Closed)
        );
    }

    #[test]
    fn error_messages_are_accounted_with_their_message_and_data() {
        let message = Outgoing::error(
            RequestId::Number(1),
            RpcError::new(-32801, "content modified"),
        );
        assert!(estimated_bytes(&message) > message_plain_size("content modified"));
    }

    fn message_plain_size(text: &str) -> usize {
        text.len()
    }

    fn assert_received(receiver: &super::OutgoingReceiver, expected: &Outgoing) {
        let received = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("message is queued");
        assert_eq!(
            serde_json::to_value(&received).expect("json"),
            serde_json::to_value(expected).expect("json")
        );
    }
}
