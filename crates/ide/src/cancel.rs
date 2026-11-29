use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Why a request stopped before producing a complete result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancelled {
    /// The client cancelled the request, or its deadline expired.
    Requested,
    /// A newer revision arrived while the request was running.
    Stale,
}

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requested => f.write_str("request cancelled"),
            Self::Stale => f.write_str("request snapshot is stale"),
        }
    }
}

impl std::error::Error for Cancelled {}

/// The result of a feature that can be cancelled.
pub type Cancellable<T> = Result<T, Cancelled>;

/// A cooperative cancellation flag with an optional deadline.
///
/// Clones share the flag, so the dispatcher can cancel a running task while the
/// worker holds its own handle. The deadline is evaluated on read; nothing
/// wakes a thread when it expires, and no timer thread is needed.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl CancellationToken {
    /// Creates a token that is never cancelled unless asked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a token that cancels itself after `budget`.
    #[must_use]
    pub fn with_deadline(mut self, budget: Duration) -> Self {
        self.deadline = Instant::now().checked_add(budget);
        self
    }

    /// Cancels every clone of this token.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Returns `true` when this token had a deadline and it has passed.
    pub fn deadline_expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// Returns `true` when the token was cancelled or its deadline expired.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// Returns [`Cancelled::Requested`] when the token is cancelled.
    pub fn check(&self) -> Cancellable<()> {
        if self.is_cancelled() {
            Err(Cancelled::Requested)
        } else {
            Ok(())
        }
    }
}
