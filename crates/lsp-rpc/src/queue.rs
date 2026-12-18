//! Bounded, byte-accounted priority queues.
//!
//! The transport and the dispatcher share these queues: the reader pushes
//! client messages into fixed lanes, workers push outcomes into an internal
//! lane, and the dispatcher pops the highest-priority nonempty lane first.
//! Every lane has a message cap and a byte cap; admission is explicit and
//! never allocates beyond the configured budgets.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The limits of one queue lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest number of queued items.
    pub max_messages: usize,
    /// The largest accounted size of queued items in bytes.
    pub max_bytes: usize,
}

impl Limits {
    /// Builds lane limits.
    pub const fn new(max_messages: usize, max_bytes: usize) -> Self {
        Self {
            max_messages,
            max_bytes,
        }
    }
}

/// The accounting of one lane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneStats {
    /// The currently queued items.
    pub messages: usize,
    /// The currently accounted queued bytes.
    pub bytes: usize,
    /// The highest number of items ever queued at once.
    pub peak_messages: usize,
    /// The highest accounted bytes ever queued at once.
    pub peak_bytes: usize,
    /// The total number of items removed by the receiver.
    pub received: u64,
}

/// Why a message could not be enqueued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The lane or its byte budget is full.
    Full,
    /// The receiver was dropped or closed.
    Closed,
}

/// Why a receive did not return a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvTimeoutError {
    /// No message arrived before the timeout.
    Timeout,
    /// The queue is closed and empty.
    Closed,
}

struct Queued<T> {
    item: T,
    bytes: usize,
}

struct Lane<T> {
    limits: Limits,
    queue: VecDeque<Queued<T>>,
    bytes: usize,
    peak_messages: usize,
    peak_bytes: usize,
    received: u64,
}

struct State<T> {
    lanes: Vec<Lane<T>>,
    closed: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
    space: Condvar,
}

/// A bounded multi-lane queue.
///
/// Lanes are ordered by priority: lane 0 is served first, then lane 1, and so
/// on. Each lane has independent limits so pressure on a low-priority lane
/// never consumes the reserved capacity of a control lane.
pub struct PriorityQueue<T> {
    shared: Arc<Shared<T>>,
}

impl<T> PriorityQueue<T> {
    /// Creates a queue with one lane per limit entry.
    ///
    /// # Errors
    ///
    /// Returns `None` when no lane is configured.
    pub fn new(limits: &[Limits]) -> Option<Self> {
        if limits.is_empty() {
            return None;
        }
        let lanes = limits
            .iter()
            .copied()
            .map(|limits| Lane {
                limits,
                queue: VecDeque::new(),
                bytes: 0,
                peak_messages: 0,
                peak_bytes: 0,
                received: 0,
            })
            .collect();
        Some(Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    lanes,
                    closed: false,
                }),
                ready: Condvar::new(),
                space: Condvar::new(),
            }),
        })
    }

    /// Creates a sender handle.
    pub fn sender(&self) -> PrioritySender<T> {
        PrioritySender {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Creates the single receiver handle.
    ///
    /// Dropping or closing the receiver marks the queue closed and wakes every
    /// blocked sender.
    pub fn receiver(&self) -> PriorityReceiver<T> {
        PriorityReceiver {
            shared: Arc::clone(&self.shared),
        }
    }
}

/// The sending side of a [`PriorityQueue`].
pub struct PrioritySender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> Clone for PrioritySender<T> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> PrioritySender<T> {
    /// Tries to enqueue without blocking, returning the item on failure.
    pub fn try_push(&self, lane: usize, item: T, bytes: usize) -> Result<(), (T, SendError)> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return Err((item, SendError::Closed));
        }
        let Some(target) = state.lanes.get_mut(lane) else {
            return Err((item, SendError::Full));
        };
        if bytes > target.limits.max_bytes
            || target.queue.len() >= target.limits.max_messages
            || target.bytes.saturating_add(bytes) > target.limits.max_bytes
        {
            return Err((item, SendError::Full));
        }
        target.queue.push_back(Queued { item, bytes });
        target.bytes += bytes;
        target.peak_messages = target.peak_messages.max(target.queue.len());
        target.peak_bytes = target.peak_bytes.max(target.bytes);
        drop(state);
        self.shared.ready.notify_one();
        Ok(())
    }

    /// Tries to enqueue without blocking.
    pub fn try_send(&self, lane: usize, item: T, bytes: usize) -> Result<(), SendError> {
        self.try_push(lane, item, bytes).map_err(|(_, error)| error)
    }

    /// Enqueues, waiting for space when the lane is full.
    ///
    /// A message larger than the lane's byte budget is rejected immediately so
    /// a sender can never wait forever for impossible space.
    pub fn send(&self, lane: usize, item: T, bytes: usize) -> Result<(), SendError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.closed {
                return Err(SendError::Closed);
            }
            let Some(target) = state.lanes.get_mut(lane) else {
                return Err(SendError::Full);
            };
            if bytes > target.limits.max_bytes {
                return Err(SendError::Full);
            }
            if target.queue.len() < target.limits.max_messages
                && target.bytes.saturating_add(bytes) <= target.limits.max_bytes
            {
                target.queue.push_back(Queued { item, bytes });
                target.bytes += bytes;
                target.peak_messages = target.peak_messages.max(target.queue.len());
                target.peak_bytes = target.peak_bytes.max(target.bytes);
                drop(state);
                self.shared.ready.notify_one();
                return Ok(());
            }
            state = self
                .shared
                .space
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Returns the accounting of every lane.
    pub fn stats(&self) -> Vec<LaneStats> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.lanes.iter().map(lane_stats).collect()
    }

    /// Closes the queue, waking blocked senders and receivers.
    pub fn close(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        drop(state);
        self.shared.ready.notify_all();
        self.shared.space.notify_all();
    }
}

/// The receiving side of a [`PriorityQueue`].
pub struct PriorityReceiver<T> {
    shared: Arc<Shared<T>>,
}

impl<T> PriorityReceiver<T> {
    /// Receives the highest-priority queued item, waiting up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(item) = pop(&mut state) {
                drop(state);
                self.shared.space.notify_one();
                return Ok(item);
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

    /// Receives the highest-priority queued item, waiting until one exists or
    /// the queue closes and drains.
    pub fn recv(&self) -> Result<T, RecvTimeoutError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(item) = pop(&mut state) {
                drop(state);
                self.shared.space.notify_one();
                return Ok(item);
            }
            if state.closed {
                return Err(RecvTimeoutError::Closed);
            }
            state = self
                .shared
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Receives immediately when an item is queued.
    pub fn try_recv(&self) -> Option<T> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let item = pop(&mut state);
        drop(state);
        if item.is_some() {
            self.shared.space.notify_one();
        }
        item
    }

    /// Returns the accounting of every lane.
    pub fn stats(&self) -> Vec<LaneStats> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.lanes.iter().map(lane_stats).collect()
    }

    /// Closes the queue and wakes every waiter.
    pub fn close(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        drop(state);
        self.shared.ready.notify_all();
        self.shared.space.notify_all();
    }
}

impl<T> Drop for PriorityReceiver<T> {
    fn drop(&mut self) {
        self.close();
    }
}

fn lane_stats<T>(lane: &Lane<T>) -> LaneStats {
    LaneStats {
        messages: lane.queue.len(),
        bytes: lane.bytes,
        peak_messages: lane.peak_messages,
        peak_bytes: lane.peak_bytes,
        received: lane.received,
    }
}

fn pop<T>(state: &mut State<T>) -> Option<T> {
    for lane in &mut state.lanes {
        if let Some(queued) = lane.queue.pop_front() {
            lane.bytes = lane.bytes.saturating_sub(queued.bytes);
            lane.received += 1;
            return Some(queued.item);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Limits, PriorityQueue, RecvTimeoutError, SendError};

    #[test]
    fn byte_and_count_limits_are_enforced_per_lane() {
        let queue = PriorityQueue::new(&[Limits::new(2, 100), Limits::new(1, 10)]).expect("lanes");
        let sender = queue.sender();
        let receiver = queue.receiver();
        assert_eq!(sender.try_send(0, 1, 60), Ok(()));
        assert_eq!(sender.try_send(0, 2, 50), Err(SendError::Full));
        assert_eq!(sender.try_send(1, 3, 11), Err(SendError::Full));
        assert_eq!(sender.try_send(1, 4, 10), Ok(()));
        assert_eq!(sender.try_send(0, 5, 10), Ok(()));
        assert_eq!(sender.try_send(0, 7, 40), Err(SendError::Full));
        assert_eq!(receiver.stats()[0].peak_bytes, 70);
        assert_eq!(receiver.try_recv(), Some(1));
        assert_eq!(sender.try_send(0, 6, 50), Ok(()));
        assert_eq!(receiver.try_recv(), Some(5));
        assert_eq!(receiver.try_recv(), Some(6));
        assert_eq!(receiver.try_recv(), Some(4));
        assert_eq!(receiver.try_recv(), None);
    }

    #[test]
    fn priority_lanes_are_served_in_order() {
        let queue = PriorityQueue::new(&[
            Limits::new(8, 1024),
            Limits::new(8, 1024),
            Limits::new(8, 1024),
        ])
        .expect("lanes");
        let sender = queue.sender();
        let receiver = queue.receiver();
        sender.try_send(2, "data", 4).expect("admitted");
        sender.try_send(1, "internal", 8).expect("admitted");
        sender.try_send(0, "control", 7).expect("admitted");
        assert_eq!(receiver.recv().expect("control"), "control");
        assert_eq!(receiver.recv().expect("internal"), "internal");
        assert_eq!(receiver.recv().expect("data"), "data");
    }

    #[test]
    fn a_full_data_lane_does_not_block_control_admission() {
        let queue = PriorityQueue::new(&[Limits::new(1, 64), Limits::new(1, 64)]).expect("lanes");
        let sender = queue.sender();
        let receiver = queue.receiver();
        assert_eq!(sender.try_send(1, "data", 10), Ok(()));
        assert_eq!(sender.try_send(1, "overflow", 10), Err(SendError::Full));
        assert_eq!(sender.try_send(0, "cancel", 6), Ok(()));
        assert_eq!(receiver.recv().expect("control"), "cancel");
        assert_eq!(receiver.recv().expect("data"), "data");
    }

    #[test]
    fn a_blocked_sender_wakes_when_space_opens_or_the_receiver_drops() {
        let queue = PriorityQueue::new(&[Limits::new(1, 64)]).expect("lanes");
        let sender = queue.sender();
        let receiver = queue.receiver();
        sender.try_send(0, 1, 4).expect("admitted");
        let waiting = sender.clone();
        let handle = std::thread::spawn(move || waiting.send(0, 2, 4));
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(receiver.try_recv(), Some(1));
        assert_eq!(handle.join().expect("sender"), Ok(()));
        assert_eq!(receiver.recv_timeout(Duration::from_secs(1)), Ok(2));
        drop(receiver);
        assert_eq!(sender.send(0, 3, 4), Err(SendError::Closed));
    }

    #[test]
    fn closing_drains_queued_items_before_reporting_closed() {
        let queue = PriorityQueue::new(&[Limits::new(4, 64)]).expect("lanes");
        let sender = queue.sender();
        let receiver = queue.receiver();
        sender.try_send(0, 9, 4).expect("admitted");
        receiver.close();
        assert_eq!(receiver.try_recv(), Some(9));
        assert_eq!(
            receiver.recv_timeout(Duration::from_millis(1)),
            Err(RecvTimeoutError::Closed)
        );
        assert_eq!(sender.try_send(0, 10, 4), Err(SendError::Closed));
    }

    #[test]
    fn an_empty_lane_configuration_is_rejected() {
        assert!(PriorityQueue::<u8>::new(&[]).is_none());
    }
}
