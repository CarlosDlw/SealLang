//! Cooperative cancellation and deadlines for compiler and editor work.
//!
//! A [`CancellationToken`] carries one request's cancellation state: an explicit
//! client cancel, a stale document or view revision, and a soft deadline with
//! its bounded hard deadline. Clones share the state, so the dispatcher can
//! signal a running worker while the worker holds its own handle.
//!
//! Compiler and analysis layers observe the token through the ambient scope
//! installed by [`CancellationToken::guard`]. [`checkpoint`] is the
//! thread-local hook: when a token is active it checks the token and unwinds
//! with a private cancellation payload if the work must stop. The private
//! payload is caught only at the feature boundary, so tracked queries never
//! memoize a partial result.

#![warn(missing_docs)]

use std::cell::RefCell;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use seal_metrics::{Counter, Stage, increment, record_stage};

/// The largest hard deadline any token accepts.
pub const MAX_HARD_DEADLINE: Duration = Duration::from_secs(120);

/// The hard deadline is this many times the soft deadline.
const HARD_DEADLINE_FACTOR: u32 = 5;

/// Why a request stopped before producing a complete result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancelled {
    /// The client cancelled the request.
    Requested,
    /// A newer revision or document version arrived.
    Stale,
    /// The feature's soft or hard deadline expired.
    Deadline,
}

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requested => f.write_str("request cancelled"),
            Self::Stale => f.write_str("request snapshot is stale"),
            Self::Deadline => f.write_str("request deadline expired"),
        }
    }
}

impl std::error::Error for Cancelled {}

/// The result of a feature that can be cancelled.
pub type Cancellable<T> = Result<T, Cancelled>;

const REQUESTED: u8 = 1;
const STALE: u8 = 2;

/// The immutable configuration of one token builder.
#[derive(Default)]
struct Config {
    soft_deadline: Option<Instant>,
    hard_deadline: Option<Instant>,
    hook: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    cancel_after: Option<u64>,
}

impl Config {
    fn clone_with(&self) -> Self {
        Self {
            soft_deadline: self.soft_deadline,
            hard_deadline: self.hard_deadline,
            hook: self.hook.clone(),
            cancel_after: self.cancel_after,
        }
    }
}

/// The shared state of every clone of one token.
struct State {
    flags: AtomicU8,
    requested_at: std::sync::OnceLock<Instant>,
    observed_requested: AtomicBool,
    observed_deadline: AtomicBool,
    checks: AtomicU64,
}

impl State {
    fn new() -> Self {
        Self {
            flags: AtomicU8::new(0),
            requested_at: std::sync::OnceLock::new(),
            observed_requested: AtomicBool::new(false),
            observed_deadline: AtomicBool::new(false),
            checks: AtomicU64::new(0),
        }
    }
}

/// A cooperative cancellation signal with an optional deadline.
///
/// The deadline is evaluated on read; nothing wakes a thread when it expires,
/// and no timer thread is needed. Expensive compiler and analysis loops call
/// [`checkpoint`] at bounded intervals and stop as soon as their token reports
/// cancellation.
#[derive(Clone)]
pub struct CancellationToken {
    state: Arc<State>,
    config: Arc<Config>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("requested", &self.is_requested())
            .field("stale", &self.is_stale())
            .field("deadline_expired", &self.deadline_expired())
            .field("hard_deadline_expired", &self.hard_deadline_expired())
            .finish()
    }
}

impl CancellationToken {
    /// Creates a token that is never cancelled unless asked.
    pub fn new() -> Self {
        Self {
            state: Arc::new(State::new()),
            config: Arc::new(Config::default()),
        }
    }

    /// Returns a token that stops after the soft `budget`.
    ///
    /// The hard deadline is five times the soft budget, capped at
    /// [`MAX_HARD_DEADLINE`]. Features that turn the soft deadline into a
    /// partial answer keep refining until the hard deadline.
    #[must_use]
    pub fn with_deadline(mut self, budget: Duration) -> Self {
        let now = Instant::now();
        let soft = now.checked_add(budget);
        let hard_budget = budget
            .checked_mul(HARD_DEADLINE_FACTOR)
            .unwrap_or(MAX_HARD_DEADLINE)
            .min(MAX_HARD_DEADLINE);
        let hard = now.checked_add(hard_budget);
        self.set_deadlines(soft, hard);
        self
    }

    /// Returns a token with explicit soft and hard absolute deadlines.
    #[must_use]
    pub fn with_deadlines(mut self, soft: Option<Instant>, hard: Option<Instant>) -> Self {
        self.set_deadlines(soft, hard);
        self
    }

    fn set_deadlines(&mut self, soft: Option<Instant>, hard: Option<Instant>) {
        let mut config = self.config.clone_with();
        config.soft_deadline = soft;
        config.hard_deadline = hard;
        self.config = Arc::new(config);
    }

    /// Installs a deterministic observation hook used by tests.
    ///
    /// The hook receives the 1-based count of observed checks for this token.
    /// It runs before the flags are read, so a hook can cancel or record the
    /// exact point at which a stage noticed the token.
    #[must_use]
    pub fn with_check_hook<F>(mut self, hook: F) -> Self
    where
        F: Fn(u64) + Send + Sync + 'static,
    {
        let mut config = self.config.clone_with();
        config.hook = Some(Arc::new(hook));
        self.config = Arc::new(config);
        self
    }

    /// Returns a token that cancels itself on the `checks`-th observation.
    ///
    /// This is a deterministic cancellation-injection seam for tests: no
    /// timing, threads, or sleeps are involved.
    #[must_use]
    pub fn cancel_after_checks(mut self, checks: u64) -> Self {
        let mut config = self.config.clone_with();
        config.cancel_after = Some(checks.max(1));
        self.config = Arc::new(config);
        self
    }

    /// Cancels every clone of this token with client-cancel intent.
    pub fn cancel(&self) {
        let _ = self.state.requested_at.set(Instant::now());
        self.state.flags.fetch_or(REQUESTED, Ordering::Release);
    }

    /// Marks every clone of this token stale.
    ///
    /// A stale signal stops the running computation without claiming the
    /// client cancelled it; the dispatcher decides whether to retry once or
    /// answer `ContentModified`.
    pub fn mark_stale(&self) {
        self.state.flags.fetch_or(STALE, Ordering::Release);
    }

    /// Returns the soft deadline, when the token has one.
    pub fn deadline(&self) -> Option<Instant> {
        self.config.soft_deadline
    }

    /// Returns the hard deadline, when the token has one.
    pub fn hard_deadline(&self) -> Option<Instant> {
        self.config.hard_deadline
    }

    /// Returns how long remains before the soft deadline.
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    /// Records how long the first observer took to notice a client cancel.
    fn observe_requested(&self) {
        if self.state.flags.load(Ordering::Acquire) & REQUESTED != 0
            && !self.state.observed_requested.swap(true, Ordering::AcqRel)
            && let Some(at) = self.state.requested_at.get()
        {
            record_stage(Stage::CancelObservation, at.elapsed());
        }
    }

    /// Records the first observation of an expired deadline.
    fn observe_deadline(&self) {
        if self.expired_soft_or_hard() && !self.state.observed_deadline.swap(true, Ordering::AcqRel)
        {
            increment(Counter::DeadlineExpirations);
        }
    }

    fn expired_soft_or_hard(&self) -> bool {
        let now = Instant::now();
        self.config.soft_deadline.is_some_and(|soft| now >= soft)
            || self.config.hard_deadline.is_some_and(|hard| now >= hard)
    }

    fn hard_expired(&self) -> bool {
        self.config
            .hard_deadline
            .is_some_and(|hard| Instant::now() >= hard)
    }

    fn soft_expired(&self) -> bool {
        self.config
            .soft_deadline
            .is_some_and(|soft| Instant::now() >= soft)
    }

    /// Runs the configured test hook and cancellation-after counter.
    fn tick(&self) {
        if self.config.hook.is_none() && self.config.cancel_after.is_none() {
            return;
        }
        let count = self.state.checks.fetch_add(1, Ordering::AcqRel) + 1;
        if self.config.cancel_after.is_some_and(|after| count >= after) {
            self.cancel();
        }
        if let Some(hook) = &self.config.hook {
            hook(count);
        }
    }

    /// Returns `true` when the token was explicitly cancelled.
    pub fn is_requested(&self) -> bool {
        self.state.flags.load(Ordering::Acquire) & REQUESTED != 0
    }

    /// Returns `true` when the token was marked stale.
    pub fn is_stale(&self) -> bool {
        self.state.flags.load(Ordering::Acquire) & STALE != 0 && !self.is_requested()
    }

    /// Returns `true` when this token's soft deadline has passed.
    pub fn deadline_expired(&self) -> bool {
        if self.soft_expired() || self.hard_expired() {
            self.observe_deadline();
            true
        } else {
            false
        }
    }

    /// Returns `true` when this token's hard deadline has passed.
    pub fn hard_deadline_expired(&self) -> bool {
        if self.hard_expired() {
            self.observe_deadline();
            true
        } else {
            false
        }
    }

    /// Returns `true` when the token was cancelled, marked stale, or expired.
    pub fn is_cancelled(&self) -> bool {
        if self.is_requested() {
            self.observe_requested();
            return true;
        }
        if self.is_stale() {
            return true;
        }
        if self.soft_expired() || self.hard_expired() {
            self.observe_deadline();
            return true;
        }
        false
    }

    /// Returns the active cancellation reason, if any.
    ///
    /// Precedence is client cancel, then stale, then deadline.
    pub fn reason(&self) -> Option<Cancelled> {
        self.tick();
        if self.is_requested() {
            self.observe_requested();
            Some(Cancelled::Requested)
        } else if self.is_stale() {
            Some(Cancelled::Stale)
        } else if self.soft_expired() || self.hard_expired() {
            self.observe_deadline();
            Some(Cancelled::Deadline)
        } else {
            None
        }
    }

    /// Returns the cancellation reason when the token must stop.
    ///
    /// Soft and hard deadlines return [`Cancelled::Deadline`]; client cancel
    /// returns [`Cancelled::Requested`]; a stale revision returns
    /// [`Cancelled::Stale`].
    pub fn check(&self) -> Cancellable<()> {
        match self.reason() {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    /// Returns the cancellation reason for features that answer partial
    /// results at the soft deadline.
    ///
    /// A client cancel, a stale revision, and the hard deadline stop the work;
    /// the soft deadline is left to the caller.
    pub fn check_requested(&self) -> Cancellable<()> {
        self.check_stop(true)
    }

    /// Returns whether this token must stop, optionally ignoring the soft
    /// deadline in a partial scope.
    fn stop_requested(&self, allow_soft: bool) -> bool {
        if self.is_requested() {
            self.observe_requested();
            true
        } else if self.is_stale() {
            true
        } else if self.hard_expired() || (!allow_soft && self.soft_expired()) {
            self.observe_deadline();
            true
        } else {
            false
        }
    }

    /// Returns the stop reason, optionally ignoring the soft deadline.
    fn check_stop(&self, allow_soft: bool) -> Cancellable<()> {
        self.tick();
        if self.is_requested() {
            self.observe_requested();
            Err(Cancelled::Requested)
        } else if self.is_stale() {
            Err(Cancelled::Stale)
        } else if self.hard_expired() || (!allow_soft && self.soft_expired()) {
            self.observe_deadline();
            Err(Cancelled::Deadline)
        } else {
            Ok(())
        }
    }

    /// Records an observation of an explicit cancellation, if one is pending.
    pub fn observe(&self) {
        self.observe_requested();
    }

    /// Runs `body` with this token as the ambient cancellation context.
    ///
    /// A [`checkpoint`] panic is caught and converted to the token's
    /// cancellation reason. Any other panic propagates unchanged. If `body`
    /// finishes after the token stopped, its value is discarded.
    pub fn guard<T>(&self, body: impl FnOnce() -> T) -> Cancellable<T> {
        self.guard_with(body, false)
    }

    /// Runs `body` as an ambient cancellation scope that accepts a partial
    /// result after the soft deadline.
    ///
    /// Features whose contract degrades at the soft deadline (completion, for
    /// example) use this boundary so the partial value reaches the caller. A
    /// client cancel, a stale revision, and the hard deadline still discard it.
    pub fn guard_partial<T>(&self, body: impl FnOnce() -> T) -> Cancellable<T> {
        self.guard_with(body, true)
    }

    fn guard_with<T>(&self, body: impl FnOnce() -> T, allow_soft: bool) -> Cancellable<T> {
        ACTIVE.with(|stack| {
            stack.borrow_mut().push(ActiveScope {
                token: self.clone(),
                allow_soft,
            });
        });
        let result = panic::catch_unwind(AssertUnwindSafe(body));
        ACTIVE.with(|stack| {
            stack.borrow_mut().pop();
        });
        let aborted = ABORT.with(|slot| slot.borrow_mut().take());
        match result {
            Ok(value) => match aborted {
                Some(reason) => Err(reason),
                None => match self.reason_with(allow_soft) {
                    Some(reason) => Err(reason),
                    None => Ok(value),
                },
            },
            Err(payload) => match aborted {
                Some(reason) => Err(reason),
                None => panic::resume_unwind(payload),
            },
        }
    }

    /// Returns the cancellation reason, optionally ignoring the soft deadline.
    fn reason_with(&self, allow_soft: bool) -> Option<Cancelled> {
        self.tick();
        if self.is_requested() {
            self.observe_requested();
            Some(Cancelled::Requested)
        } else if self.is_stale() {
            Some(Cancelled::Stale)
        } else if self.hard_expired() || (!allow_soft && self.soft_expired()) {
            self.observe_deadline();
            Some(Cancelled::Deadline)
        } else {
            None
        }
    }
}

/// The private payload thrown by [`checkpoint`].
struct CancelSignal;

/// Returns whether a panic payload is the internal cancellation signal.
///
/// Cancellation unwinds with a private payload that a boundary catches and
/// turns into a [`Cancelled`] result. A panic hook can use this predicate to
/// keep intentional cancellations out of error reporting; any other payload is
/// a real panic.
pub fn is_cancellation_panic(payload: &(dyn std::any::Any + Send)) -> bool {
    payload.is::<CancelSignal>()
}

/// One installed ambient cancellation scope.
#[derive(Clone)]
struct ActiveScope {
    token: CancellationToken,
    /// Whether the scope answers a partial value at the soft deadline.
    allow_soft: bool,
}

thread_local! {
    static ACTIVE: RefCell<Vec<ActiveScope>> = const { RefCell::new(Vec::new()) };
    static ABORT: RefCell<Option<Cancelled>> = const { RefCell::new(None) };
}

/// Returns the token of the innermost active scope on this thread.
pub fn active() -> Option<CancellationToken> {
    ACTIVE.with(|stack| stack.borrow().last().map(|scope| scope.token.clone()))
}

/// Returns the soft deadline of the active scope, when one exists.
pub fn active_deadline() -> Option<Instant> {
    active().and_then(|token| token.deadline())
}

/// Returns whether the active scope must stop now.
///
/// A partial scope ignores its soft deadline: destructive stops still apply
/// for a client cancel, a stale revision, and the hard deadline.
pub fn active_cancelled() -> bool {
    ACTIVE.with(|stack| {
        let Some(scope) = stack.borrow().last().cloned() else {
            return false;
        };
        scope.token.stop_requested(scope.allow_soft)
    })
}

/// Checks the active token and unwinds with the private cancellation payload
/// when it must stop.
///
/// This is a no-op when no token scope is active, so compiler entry points
/// used outside an editor request pay one thread-local check and nothing else.
pub fn checkpoint() {
    let Some(scope) = ACTIVE.with(|stack| stack.borrow().last().cloned()) else {
        return;
    };
    if let Err(reason) = scope.token.check_stop(scope.allow_soft) {
        ABORT.with(|slot| *slot.borrow_mut() = Some(reason));
        panic::panic_any(CancelSignal);
    }
}

/// Takes and clears the cancellation reason recorded by [`checkpoint`].
///
/// A boundary that catches its own panic can consult this after a Salsa
/// unwind: Salsa may convert the private panic payload, but the reason stays
/// on the thread that observed it.
pub fn take_abort() -> Option<Cancelled> {
    ABORT.with(|slot| slot.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use super::{CancellationToken, Cancelled, checkpoint};
    use crate::take_abort;

    #[test]
    fn explicit_cancel_wins_over_stale_and_deadline() {
        let token = CancellationToken::new().with_deadline(Duration::ZERO);
        token.mark_stale();
        token.cancel();
        assert_eq!(token.check(), Err(Cancelled::Requested));
    }

    #[test]
    fn stale_wins_over_deadline() {
        let token = CancellationToken::new().with_deadline(Duration::ZERO);
        token.mark_stale();
        assert_eq!(token.check(), Err(Cancelled::Stale));
    }

    #[test]
    fn soft_and_hard_deadlines_return_deadline() {
        let now = Instant::now();
        let soft_only = CancellationToken::new().with_deadlines(
            now.checked_sub(Duration::from_millis(1)),
            now.checked_add(Duration::from_secs(60)),
        );
        assert!(soft_only.deadline_expired());
        assert!(!soft_only.hard_deadline_expired());
        assert_eq!(soft_only.check(), Err(Cancelled::Deadline));

        let hard = CancellationToken::new().with_deadlines(
            now.checked_sub(Duration::from_millis(1)),
            now.checked_sub(Duration::from_millis(1)),
        );
        assert!(hard.hard_deadline_expired());
        assert_eq!(hard.check(), Err(Cancelled::Deadline));

        let zero = CancellationToken::new().with_deadline(Duration::ZERO);
        assert!(zero.deadline_expired());
        assert!(zero.hard_deadline_expired());
        let future = CancellationToken::new().with_deadline(Duration::from_secs(60));
        assert!(!future.deadline_expired());
        assert!(!future.hard_deadline_expired());
        assert!(future.check().is_ok());
    }

    #[test]
    fn a_partial_scope_ignores_the_soft_deadline_at_checkpoints() {
        let now = Instant::now();
        let soft_only = CancellationToken::new().with_deadlines(
            now.checked_sub(Duration::from_millis(1)),
            now.checked_add(Duration::from_secs(60)),
        );
        assert_eq!(
            soft_only.guard_partial(|| {
                checkpoint();
                7
            }),
            Ok(7)
        );

        let hard = CancellationToken::new().with_deadlines(
            now.checked_sub(Duration::from_millis(1)),
            now.checked_sub(Duration::from_millis(1)),
        );
        assert_eq!(
            hard.guard_partial(|| {
                checkpoint();
                7
            }),
            Err(Cancelled::Deadline)
        );
    }

    #[test]
    fn cancel_after_checks_stops_at_the_configured_observation() {
        let token = CancellationToken::new().cancel_after_checks(2);
        assert!(token.check().is_ok());
        assert_eq!(token.check(), Err(Cancelled::Requested));
        assert!(token.is_requested());
    }

    #[test]
    fn a_check_hook_observes_every_check_in_order() {
        let seen = Arc::new(AtomicU64::new(0));
        let recorder = Arc::clone(&seen);
        let token = CancellationToken::new().with_check_hook(move |count| {
            recorder.fetch_add(count, Ordering::Relaxed);
        });
        assert!(token.check().is_ok());
        assert!(token.check().is_ok());
        assert_eq!(seen.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn guard_installs_the_context_and_catches_checkpoints() {
        let token = CancellationToken::new().cancel_after_checks(1);
        let result = token.guard(|| {
            checkpoint();
            7
        });
        assert_eq!(result, Err(Cancelled::Requested));
        // The abort reason is consumed by the boundary.
        assert_eq!(take_abort(), None);
    }

    #[test]
    fn guard_propagates_non_cancellation_panics() {
        let token = CancellationToken::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = token.guard(|| panic!("unrelated failure"));
        }));
        assert!(result.is_err());
    }

    #[test]
    fn checkpoint_is_a_noop_outside_a_guard() {
        checkpoint();
        assert!(CancellationToken::new().check().is_ok());
    }

    #[test]
    fn cancellation_payload_is_distinguished_from_a_real_panic() {
        assert!(super::is_cancellation_panic(&super::CancelSignal));
        assert!(!super::is_cancellation_panic(&7_u32));
        assert!(!super::is_cancellation_panic(&"unrelated"));
    }
}
