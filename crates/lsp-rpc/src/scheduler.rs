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
use std::time::Instant;

use seal_metrics::{Gauge, Stage, Timer, add_gauge, set_gauge};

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
    submitted: Instant,
}

impl Task {
    /// Wraps a closure.
    pub fn new(run: impl FnOnce() + Send + 'static) -> Self {
        Self {
            run: Box::new(run),
            submitted: Instant::now(),
        }
    }
}

/// A fixed pool of workers with three priority lanes.
///
/// The pool owns its threads. Shutdown closes the queues and joins workers
/// within a bounded deadline; dropping the pool closes the queues and detaches
/// any worker that did not finish, so a stalled task never blocks the process
/// exit path.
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
    ///
    /// # Errors
    ///
    /// Returns the OS error when any worker thread cannot be spawned.
    pub fn new(threads: usize) -> std::io::Result<Self> {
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
                .spawn(move || worker(shared))?;
            workers.push(handle);
        }
        Ok(Self { shared, workers })
    }

    /// Closes the queues and joins workers within `timeout`.
    ///
    /// Returns `true` when every worker finished before the deadline. Workers
    /// that did not finish are detached so the caller can still exit.
    pub fn shutdown(&mut self, timeout: std::time::Duration) -> bool {
        self.close();
        let deadline = Instant::now() + timeout;
        let mut index = 0;
        while index < self.workers.len() {
            if self.workers[index].is_finished() {
                let worker = self.workers.remove(index);
                let _ = worker.join();
                continue;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(std::time::Duration::from_millis(1));
            index = 0;
        }
        true
    }

    fn close(&self) {
        {
            let mut queues = self
                .shared
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queues.closed = true;
            record_queues(&queues);
        }
        self.shared.ready.notify_all();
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
        record_queues(&queues);
        drop(queues);
        self.shared.ready.notify_one();
        true
    }
}

impl Drop for TaskPool {
    fn drop(&mut self) {
        self.close();
        // Dropping a JoinHandle detaches the thread; the process exit path
        // already ran the bounded join in `shutdown`.
        self.workers.clear();
    }
}

fn record_queues(queues: &Queues) {
    set_gauge(Gauge::QueueLatency, queues.latency.len() as u64);
    set_gauge(Gauge::QueueNormal, queues.normal.len() as u64);
    set_gauge(Gauge::QueueBackground, queues.background.len() as u64);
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
                    record_queues(&queues);
                    break task;
                }
                if let Some(task) = queues.normal.pop_front() {
                    record_queues(&queues);
                    break task;
                }
                if let Some(task) = queues.background.pop_front() {
                    record_queues(&queues);
                    break task;
                }
                queues = shared
                    .ready
                    .wait(queues)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        seal_metrics::record_stage(Stage::QueueWait, task.submitted.elapsed());
        add_gauge(Gauge::ActiveTasks, 1);
        let trace = seal_metrics::TraceScope::new("task");
        let feature = Timer::start(Stage::Feature);
        let result = panic::catch_unwind(AssertUnwindSafe(|| (task.run)()));
        drop(feature);
        drop(trace);
        add_gauge(Gauge::ActiveTasks, -1);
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
        let pool = TaskPool::new(1).expect("pool starts");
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
        let pool = TaskPool::new(1).expect("pool starts");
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
        assert_eq!(TaskPool::new(0).expect("pool starts").worker_count(), 1);
    }

    #[test]
    fn shutdown_rejects_new_work_after_closing() {
        let mut pool = TaskPool::new(1).expect("pool starts");
        assert!(pool.shutdown(Duration::from_secs(1)));
        assert!(!pool.spawn(
            Lane::Normal,
            Task::new(|| panic!("a closed pool must not run work")),
        ));
    }

    #[test]
    fn the_default_pool_size_is_bounded() {
        let threads = default_threads();
        assert!((2..=8).contains(&threads));
    }

    #[test]
    fn a_full_lane_rejects_new_work_without_dropping_queued_tasks() {
        let pool = TaskPool::new(1).expect("pool starts");
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        assert!(pool.spawn(
            Lane::Background,
            Task::new(move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
            }),
        ));
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the blocking task starts");

        let ran = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let capacity = Lane::Background.capacity();
        for _ in 0..capacity {
            let ran = std::sync::Arc::clone(&ran);
            assert!(pool.spawn(
                Lane::Background,
                Task::new(move || {
                    ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
            ));
        }
        assert!(!pool.spawn(
            Lane::Background,
            Task::new(|| panic!("a rejected task must not run")),
        ));
        drop(release_tx);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ran.load(std::sync::atomic::Ordering::SeqCst) < capacity {
            assert!(
                std::time::Instant::now() < deadline,
                "every accepted task runs"
            );
            std::thread::yield_now();
        }
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), capacity);
    }

    #[test]
    fn latency_tasks_run_before_background_tasks() {
        let pool = TaskPool::new(1).expect("pool starts");
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        assert!(pool.spawn(
            Lane::Background,
            Task::new(move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
            }),
        ));
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the blocking task starts");

        let (tx, rx) = mpsc::channel();
        for id in [1, 2] {
            let tx = tx.clone();
            assert!(pool.spawn(
                Lane::Background,
                Task::new(move || {
                    let _ = tx.send(id);
                }),
            ));
        }
        for id in [10, 20] {
            let tx = tx.clone();
            assert!(pool.spawn(
                Lane::Latency,
                Task::new(move || {
                    let _ = tx.send(id);
                }),
            ));
        }
        drop(tx);
        drop(release_tx);
        let mut order = Vec::new();
        for _ in 0..4 {
            order.push(
                rx.recv_timeout(Duration::from_secs(5))
                    .expect("task reports"),
            );
        }
        assert_eq!(order, vec![20, 10, 1, 2]);
    }
}
