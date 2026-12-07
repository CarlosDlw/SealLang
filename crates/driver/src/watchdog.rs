//! The wall-clock guard around one compiler invocation.
//!
//! A Watchdog is deliberately small: a thread blocks on a channel, and if the
//! channel stays quiet for the configured number of seconds it stores `true`
//! into the session's cancellation flag and exits. It never formats a
//! diagnostic, never touches the compiler, and never holds a borrow of the
//! session that could outlive the compilation. The chain's next step or host
//! call is what turns that flag into `E2326`.
//!
//! The guard is joined in [`Drop`], so the thread cannot outlive the session or
//! race the final report. Dropping the sender disconnects the channel, which
//! wakes the thread without cancelling anything: a build that finished first is
//! not failed by its own timer.

use std::fmt;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use seal_session::Session;

/// Why a watchdog could not be started.
#[derive(Debug)]
pub(crate) enum WatchdogError {
    /// A zero-second timeout would cancel before the build can make progress.
    ZeroSeconds,
    /// The operating system refused to create the timer thread.
    Spawn(std::io::Error),
}

impl fmt::Display for WatchdogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroSeconds => {
                formatter.write_str("`--macro-watchdog` must be at least one second")
            }
            Self::Spawn(error) => write!(formatter, "cannot start the macro watchdog: {error}"),
        }
    }
}

impl std::error::Error for WatchdogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ZeroSeconds => None,
            Self::Spawn(error) => Some(error),
        }
    }
}

/// A running watchdog; dropping it stops and joins the timer thread.
#[derive(Debug)]
pub(crate) struct Watchdog {
    /// Dropping this disconnects the channel, which wakes the thread.
    sender: Option<Sender<()>>,
    /// The timer thread, joined when the guard leaves scope.
    thread: Option<JoinHandle<()>>,
    /// Whether the thread has finished, exposed to tests that assert the join.
    #[cfg(test)]
    finished: Arc<AtomicBool>,
}

impl Watchdog {
    /// Starts a watchdog, or returns `None` when the option is disabled.
    ///
    /// `None` is not an error: it is how a compiler invocation says it has no
    /// wall-clock guard. `Some(0)` is rejected because a zero timeout would stop
    /// the first chain before it could make any progress; the CLI rejects the
    /// same value as a usage error.
    pub(crate) fn start(
        session: &Session,
        seconds: Option<u64>,
    ) -> Result<Option<Self>, WatchdogError> {
        let Some(seconds) = seconds else {
            return Ok(None);
        };
        if seconds == 0 {
            return Err(WatchdogError::ZeroSeconds);
        }
        let flag = session.cancellation_flag();
        #[cfg(test)]
        let finished = Arc::new(AtomicBool::new(false));
        #[cfg(test)]
        let thread_finished = Arc::clone(&finished);
        let (sender, receiver) = mpsc::channel();
        let timeout = Duration::from_secs(seconds);
        let thread = thread::Builder::new()
            .name("seal-macro-watchdog".to_owned())
            .spawn(move || {
                match receiver.recv_timeout(timeout) {
                    // A message is the testable form of expiry: it drives the
                    // same branch without sleeping for the wall-clock timeout.
                    Err(RecvTimeoutError::Timeout) | Ok(()) => {
                        flag.store(true, Ordering::Relaxed);
                    }
                    // A disconnected channel means the compilation finished:
                    // the guard is dropping, and no cancellation is requested.
                    Err(RecvTimeoutError::Disconnected) => {}
                }
                #[cfg(test)]
                thread_finished.store(true, Ordering::Relaxed);
            })
            .map_err(WatchdogError::Spawn)?;
        Ok(Some(Self {
            sender: Some(sender),
            thread: Some(thread),
            #[cfg(test)]
            finished,
        }))
    }

    /// Triggers the timer immediately, for a test that must not sleep.
    #[cfg(test)]
    pub(crate) fn signal(&self) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(());
        }
    }

    /// Returns the flag the timer thread sets when it exits.
    ///
    /// The test captures this handle before dropping the guard, then asserts the
    /// join completed without relying on a sleep or on scheduler timing.
    #[cfg(test)]
    pub(crate) fn finished_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.finished)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        // Disconnect first: the blocked receive returns `Disconnected` at once,
        // and the thread does not request cancellation on the way out.
        drop(self.sender.take());
        if let Some(thread) = self.thread.take() {
            // The timer has no diagnostic or panic path. A panic here would mean
            // the watchdog itself is broken, and joining would only hide the
            // original failure while the process unwinds.
            let _ = thread.join();
        }
    }
}
