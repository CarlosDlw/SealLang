//! A fixed pool of analysis workers with three priority lanes.
//!
//! The pool is protocol-agnostic: it runs closures and knows nothing about
//! requests. The server decides which lane a task belongs to and what to do
//! with a rejected task.
//!
//! A latency task is what the user is waiting for right now; it is never
//! queued behind analysis. Background tasks run when nothing else does. A full
//! lane rejects the new task instead of silently dropping an old one, so the
//! caller can answer every request exactly once.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// Stack size for every analysis worker.
///
/// The parser and the macro expander recurse; input within the compiler's own
/// depth limits needs the same 8 MiB the compiler's main thread has. A worker
/// that overflows aborts the process, so this is not a tuning knob.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

/// The priority of a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// Hover, symbols, tokens: newest first, small deadline.
    Latency,
    /// References, rename, outlines: first in, first out.
    Normal,
    /// Diagnostics and indexing: first in, first out, lowest priority.
    Background,
}

impl Lane {
    /// The maximum number of queued tasks for this lane.
    const fn capacity(self) -> usize {
        match self {
            Self::Latency => 64,
            Self::Normal => 128,
            Self::Background => 256,
        }
    }
}

/// One unit of work. The closure is responsible for reporting its outcome.
pub struct Task {
    run: Box<dyn FnOnce() + Send + 'static>,
}

impl Task {
    /// Wraps a closure.
    pub fn new(run: impl FnOnce() + Send + 'static) -> Self {
        Self { run: Box::new(run) }
    }
}

/// A fixed pool of workers with three priority lanes.
///
/// The pool owns its threads. Dropping it closes the queues and joins every
/// worker; tasks that are already running observe their cancellation token and
/// return promptly, which is what lets `exit` finish quickly.
pub struct TaskPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

struct Shared {
    queues: Mutex<Queues>,
    ready: Condvar,
}

struct Queues {
    latency: Vec<Task>,
    normal: VecDeque<Task>,
    background: VecDeque<Task>,
    closed: bool,
}

impl TaskPool {
    /// Starts a pool with at least one worker.
    pub fn new(threads: usize) -> Self {
        let threads = threads.max(1);
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues {
                latency: Vec::new(),
                normal: VecDeque::new(),
                background: VecDeque::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        });
        let mut workers = Vec::with_capacity(threads);
        for index in 0..threads {
            let shared = Arc::clone(&shared);
            let handle = thread::Builder::new()
                .name(format!("seal-lsp-worker-{index}"))
                .stack_size(WORKER_STACK_BYTES)
                .spawn(move || worker(shared))
                .expect("analysis worker thread starts");
            workers.push(handle);
        }
        Self { shared, workers }
    }

    /// Returns the number of worker threads.
    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }

    /// Queues a task, or returns `false` when the pool is closed or the lane
    /// is full.
    ///
    /// A rejected task is never dropped silently: its caller answers the
    /// request with an error or retries the background job later, so every
    /// client request still receives exactly one response.
    pub fn spawn(&self, lane: Lane, task: Task) -> bool {
        let mut queues = self
            .shared
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queues.closed {
            return false;
        }
        match lane {
            Lane::Latency => {
                if queues.latency.len() >= Lane::Latency.capacity() {
                    return false;
                }
                queues.latency.push(task);
            }
            Lane::Normal => {
                if queues.normal.len() >= Lane::Normal.capacity() {
                    return false;
                }
                queues.normal.push_back(task);
            }
            Lane::Background => {
                if queues.background.len() >= Lane::Background.capacity() {
                    return false;
                }
                queues.background.push_back(task);
            }
        }
        drop(queues);
        self.shared.ready.notify_one();
        true
    }
}

impl Drop for TaskPool {
    fn drop(&mut self) {
        {
            let mut queues = self
                .shared
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queues.closed = true;
        }
        self.shared.ready.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn worker(shared: Arc<Shared>) {
    loop {
        let task = {
            let mut queues = shared
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loop {
                if queues.closed {
                    return;
                }
                if let Some(task) = queues.latency.pop() {
                    break task;
                }
                if let Some(task) = queues.normal.pop_front() {
                    break task;
                }
                if let Some(task) = queues.background.pop_front() {
                    break task;
                }
                queues = shared
                    .ready
                    .wait(queues)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        let result = panic::catch_unwind(AssertUnwindSafe(|| (task.run)()));
        if result.is_err() {
            // The task's own boundary reports panics; this is the last resort
            // that keeps the worker alive if that boundary is ever bypassed.
        }
    }
}

/// The default worker count: one fewer than the cores, clamped to `2..=8`.
pub fn default_threads() -> usize {
    let cores = thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(2);
    cores.saturating_sub(1).clamp(2, 8)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{Lane, Task, TaskPool, default_threads};

    #[test]
    fn every_queued_task_runs() {
        let pool = TaskPool::new(1);
        let (tx, rx) = mpsc::channel();
        for index in 0..3 {
            let tx = tx.clone();
            pool.spawn(
                Lane::Background,
                Task::new(move || {
                    let _ = tx.send(index);
                }),
            );
        }
        drop(tx);
        let mut received = Vec::new();
        for _ in 0..3 {
            received.push(
                rx.recv_timeout(Duration::from_secs(5))
                    .expect("task reports"),
            );
        }
        received.sort_unstable();
        assert_eq!(received, vec![0, 1, 2]);
    }

    #[test]
    fn a_panicking_task_does_not_kill_the_worker() {
        let pool = TaskPool::new(1);
        let (tx, rx) = mpsc::channel();
        pool.spawn(Lane::Normal, Task::new(|| panic!("boom")));
        pool.spawn(
            Lane::Normal,
            Task::new(move || {
                let _ = tx.send(1);
            }),
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(1));
    }

    #[test]
    fn the_pool_always_has_a_worker() {
        assert_eq!(TaskPool::new(0).worker_count(), 1);
    }

    #[test]
    fn the_default_pool_size_is_bounded() {
        let threads = default_threads();
        assert!((2..=8).contains(&threads));
    }
}
