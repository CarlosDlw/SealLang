//! The workspace loader actor.
//!
//! The loader owns all workspace discovery and file reads. The dispatcher only
//! publishes a desired load generation, watched-file read jobs, and save reads,
//! then receives lifecycle events. A newer load replaces a pending older one;
//! the server discards any load result whose generation is no longer current.

use std::collections::VecDeque;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use seal_vfs::{Change, ChangeBatch, FileState, VfsPath};
use seal_workspace::Workspace;

use crate::logging::Logger;
use crate::project;
use crate::server::Event;
use crate::transport::{EventSender, join_bounded};

/// One whole-workspace load request.
struct LoadJob {
    generation: u64,
    workspace: Workspace,
}

/// One batch of watched-file disk reads.
struct FilesJob {
    batch_id: u64,
    paths: Vec<VfsPath>,
}

/// A read of one watched-file batch or one saved document.
enum ReadJob {
    Files(FilesJob),
    Save(VfsPath),
}

struct State {
    pending_load: Option<LoadJob>,
    active_load: bool,
    reads: VecDeque<ReadJob>,
    active_reads: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// The handle to the loader actor.
pub(crate) struct Loader {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Loader {
    /// Spawns the loader thread.
    pub(crate) fn new(
        events: EventSender,
        logger: Logger,
        load_delay: Option<Duration>,
        read_delay: Option<Duration>,
        load_failure: Option<String>,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pending_load: None,
                active_load: false,
                reads: VecDeque::new(),
                active_reads: 0,
                shutdown: false,
            }),
            wake: Condvar::new(),
        });
        let actor_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("seal-lsp-loader".to_owned())
            .spawn(move || {
                actor_loop(
                    actor_shared,
                    events,
                    logger,
                    load_delay,
                    read_delay,
                    load_failure,
                )
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Requests a load generation, replacing any pending load.
    pub(crate) fn load(&self, generation: u64, workspace: Workspace) -> bool {
        let mut state = lock(&self.shared);
        if state.shutdown {
            return false;
        }
        state.pending_load = Some(LoadJob {
            generation,
            workspace,
        });
        drop(state);
        self.shared.wake.notify_all();
        true
    }

    /// Requests disk reads for one watched-file notification.
    pub(crate) fn read_files(&self, batch_id: u64, paths: Vec<VfsPath>) -> bool {
        if paths.is_empty() {
            return true;
        }
        let mut state = lock(&self.shared);
        if state.shutdown {
            return false;
        }
        state
            .reads
            .push_back(ReadJob::Files(FilesJob { batch_id, paths }));
        drop(state);
        self.shared.wake.notify_all();
        true
    }

    /// Requests the disk state of one saved document.
    pub(crate) fn read_saved(&self, path: VfsPath) -> bool {
        let mut state = lock(&self.shared);
        if state.shutdown {
            return false;
        }
        state.reads.push_back(ReadJob::Save(path));
        drop(state);
        self.shared.wake.notify_all();
        true
    }

    /// Returns whether a load is queued or running on the actor.
    pub(crate) fn loading(&self) -> bool {
        let state = lock(&self.shared);
        state.pending_load.is_some() || state.active_load
    }

    /// Returns how many read jobs are queued or running.
    pub(crate) fn queued_reads(&self) -> usize {
        let state = lock(&self.shared);
        state.reads.len() + state.active_reads
    }

    /// Stops the actor and joins its thread within `timeout`.
    pub(crate) fn shutdown(&mut self, timeout: Duration) -> bool {
        {
            let mut state = lock(&self.shared);
            state.pending_load = None;
            state.reads.clear();
            state.shutdown = true;
            drop(state);
            self.shared.wake.notify_all();
        }
        let Some(thread) = self.thread.take() else {
            return true;
        };
        join_bounded(thread, timeout)
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let _ = self.shutdown(Duration::from_millis(200));
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the active read job finished.
fn finish_read(shared: &Shared) {
    let mut state = lock(shared);
    state.active_reads = state.active_reads.saturating_sub(1);
}

/// Waits for a test delay without delaying shutdown.
fn delay(shared: &Shared, delay: Option<Duration>) -> bool {
    let Some(duration) = delay else {
        return true;
    };
    let deadline = Instant::now() + duration;
    let mut state = lock(shared);
    loop {
        if state.shutdown {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let (next, _) = shared
            .wake
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(PoisonError::into_inner);
        state = next;
    }
}

fn actor_loop(
    shared: Arc<Shared>,
    events: EventSender,
    logger: Logger,
    load_delay: Option<Duration>,
    read_delay: Option<Duration>,
    load_failure: Option<String>,
) {
    loop {
        enum Next {
            Load(LoadJob),
            Read(ReadJob),
            Stop,
        }

        let next = {
            let mut state = lock(&shared);
            loop {
                if state.shutdown {
                    state.active_load = false;
                    break Next::Stop;
                }
                if let Some(load) = state.pending_load.take() {
                    state.active_load = true;
                    break Next::Load(load);
                }
                if let Some(read) = state.reads.pop_front() {
                    state.active_reads += 1;
                    break Next::Read(read);
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };

        match next {
            Next::Stop => return,
            Next::Load(job) => {
                if !delay(&shared, load_delay) {
                    return;
                }
                let result = if let Some(error) = &load_failure {
                    Err(error.clone())
                } else {
                    match panic::catch_unwind(AssertUnwindSafe(|| project::load(&job.workspace))) {
                        Ok(prepared) => Ok(prepared),
                        Err(_) => {
                            logger.error("workspace discovery panicked");
                            Err("workspace discovery panicked".to_owned())
                        }
                    }
                };
                let shutdown = {
                    let mut state = lock(&shared);
                    state.active_load = false;
                    state.shutdown
                };
                shared.wake.notify_all();
                if !shutdown {
                    let _ = events.send_internal(Event::ProjectLoaded {
                        generation: job.generation,
                        result,
                    });
                }
            }
            Next::Read(ReadJob::Files(job)) => {
                if !delay(&shared, read_delay) {
                    return;
                }
                let mut batch = ChangeBatch::new();
                for path in job.paths {
                    let state = project::read_state(&path).unwrap_or(FileState::Absent);
                    batch.push(Change::SetFile { path, state });
                }
                let _ = events.send_internal(Event::WatchedFilesRead {
                    batch_id: job.batch_id,
                    batch,
                });
                finish_read(&shared);
            }
            Next::Read(ReadJob::Save(path)) => {
                if !delay(&shared, read_delay) {
                    return;
                }
                let state = project::read_state(&path);
                let _ = events.send_internal(Event::SaveRead { path, state });
                finish_read(&shared);
            }
        }
    }
}
