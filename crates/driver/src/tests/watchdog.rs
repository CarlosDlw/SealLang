//! Cooperative cancellation and the wall-clock guard.
//!
//! Cancellation is a chain-budget fact: the session stores a flag, every charge
//! observes it, and the expansion maps the refusal to `E2326`. The watchdog is
//! only the timer that stores the flag; these tests prove it never emits a
//! diagnostic and never outlives the compilation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use seal_query::QueryKind;
use seal_session::Session;
use seal_supermacro::{BudgetLimits, ChainBudget, Charge};

use crate::tests::support::{Capture, capture_session, lower_one};
use crate::watchdog::{Watchdog, WatchdogError};

/// A definition that returns its invocation unchanged.
const PASSTHROUGH: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// One program with one call.
fn single_call() -> String {
    format!("{PASSTHROUGH}func main() -> i32 {{ pass!(1) as i32 }}\n")
}

/// Returns the diagnostics whose code is `code`.
fn with_code(capture: &Capture, code: &str) -> Vec<seal_diagnostics::Diagnostic> {
    capture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.code().map(|value| value.as_str()) == Some(code))
        .collect()
}

/// Lowers `source` and requires the cancellation diagnostic.
///
/// The front end still builds the error HIR around a failed expansion, so the
/// HIR's presence is not what this checks: the diagnostic and the absence of a
/// memo record are the observable cancellation facts.
fn expect_cancelled(session: &Session, capture: &Capture, source: &str) {
    let _ = lower_one(session, source, 1);
    let diagnostics = with_code(capture, "E2326");
    assert_eq!(
        diagnostics.len(),
        1,
        "cancellation is reported once: {:?}",
        capture.diagnostics()
    );
    assert!(
        diagnostics[0].message().contains("cancelled"),
        "the message says the compilation was cancelled: {}",
        diagnostics[0].message()
    );
    assert!(
        diagnostics[0]
            .notes()
            .iter()
            .any(|note| note == "the compilation was cancelled"),
        "the watchdog note is present: {:?}",
        diagnostics[0].notes()
    );
}

#[test]
fn cancellation_is_reported_as_e2326() {
    let (session, capture) = capture_session();
    session.cancel();
    expect_cancelled(&session, &capture, &single_call());
    assert!(
        with_code(&capture, "E2321").is_empty(),
        "a cancelled chain is not a step-limit failure: {:?}",
        capture.diagnostics()
    );
}

#[test]
fn cancelling_before_the_run_reports_the_chain() {
    let (session, capture) = capture_session();
    session.cancel();
    expect_cancelled(&session, &capture, &single_call());
    let diagnostics = with_code(&capture, "E2326");
    assert!(
        diagnostics[0]
            .notes()
            .iter()
            .any(|note| note.contains("the chain ran: pass")),
        "the note names the invocation that stopped: {:?}",
        diagnostics[0].notes()
    );
}

#[test]
fn a_cancelled_run_leaves_no_frame_open() {
    let (session, capture) = capture_session();
    session.cancel();
    expect_cancelled(&session, &capture, &single_call());

    // A new request clears the flag. The cancelled chain was unwound by the
    // frame guard, so this run's first invocation is depth zero again.
    session.reset_for_request();
    let source = format!("{}// a note\n", single_call());
    let lowered = lower_one(&session, &source, 2).expect("the fresh run lowers");
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let record = hir
        .supermacro_expansions()
        .first()
        .expect("the fresh invocation is recorded");
    assert_eq!(record.depth, 0, "the fresh chain starts at the top");
    assert_eq!(
        record.cost.expansions, 1,
        "only the fresh invocation ran on this chain"
    );
}

#[test]
fn a_cancelled_run_inserts_no_query_record() {
    let (session, capture) = capture_session();
    session.cancel();
    expect_cancelled(&session, &capture, &single_call());
    assert!(
        !session
            .queries()
            .stats()
            .by_kind
            .contains_key(&QueryKind::MacroExpansion),
        "the cancelled key never reached the memo table"
    );

    // A request after clearing cancellation executes instead of hitting a
    // record the cancelled run must not have inserted.
    session.reset_for_request();
    let source = format!("{}// a note\n", single_call());
    let _ = lower_one(&session, &source, 2).expect("the fresh run lowers");
    let expansions = session
        .queries()
        .stats()
        .by_kind
        .get(&QueryKind::MacroExpansion)
        .cloned()
        .unwrap_or_default();
    assert_eq!(expansions.misses, 1, "the fresh run computed the expansion");
    assert_eq!(expansions.hits, 0, "there was no cancelled record to hit");
}

#[test]
fn a_cancelled_hit_charge_is_not_half_applied() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut budget = ChainBudget::new(BudgetLimits::default());
    budget.observe_cancellation(Arc::clone(&flag));
    budget
        .charge_record(Charge {
            steps: 2,
            tokens: 3,
            host_calls: 1,
            expansions: 0,
        })
        .expect("the first replay fits");

    flag.store(true, Ordering::Relaxed);
    let refused = budget
        .charge_record(Charge {
            steps: 2,
            tokens: 3,
            host_calls: 1,
            expansions: 0,
        })
        .expect_err("the cancelled replay is refused");
    assert_eq!(
        refused.kind,
        seal_supermacro::BudgetKind::Cancelled,
        "the replay names cancellation, not a resource"
    );
    assert_eq!(budget.steps_used(), 2, "no step was replayed");
    assert_eq!(budget.tokens_emitted(), 3, "no token was replayed");
    assert_eq!(budget.host_calls(), 1, "no host call was replayed");
}

#[test]
fn the_timer_thread_cancels_when_signalled() {
    let (session, _) = capture_session();
    let watchdog = Watchdog::start(&session, Some(60))
        .expect("the watchdog starts")
        .expect("a sixty-second guard is enabled");
    let finished = watchdog.finished_flag();
    watchdog.signal();
    drop(watchdog);

    assert!(session.is_cancelled(), "the timer requested cancellation");
    assert!(
        finished.load(Ordering::Relaxed),
        "the timer thread finished before the guard returned"
    );
}

#[test]
fn the_timer_thread_is_joined_on_drop() {
    let (session, _) = capture_session();
    let watchdog = Watchdog::start(&session, Some(60))
        .expect("the watchdog starts")
        .expect("a sixty-second guard is enabled");
    let finished = watchdog.finished_flag();
    // Disconnecting the channel wakes the thread. The join in `Drop` is what
    // makes this assertion deterministic: there is no sleep and no poll.
    drop(watchdog);
    assert!(
        finished.load(Ordering::Relaxed),
        "Drop joined the timer thread before returning"
    );
    assert!(
        !session.is_cancelled(),
        "a compilation that finished first is not cancelled by its own guard"
    );
}

#[test]
fn a_zero_second_watchdog_is_rejected() {
    let (session, _) = capture_session();
    let error = Watchdog::start(&session, Some(0)).expect_err("zero seconds is not a guard");
    assert!(matches!(error, WatchdogError::ZeroSeconds));
}

#[test]
fn a_disabled_watchdog_starts_no_thread() {
    let (session, _) = capture_session();
    let watchdog = Watchdog::start(&session, None).expect("no watchdog is not an error");
    assert!(watchdog.is_none(), "an omitted flag starts no thread");
    assert!(!session.is_cancelled());
}

#[test]
fn an_observed_cancellation_stops_a_charge_without_spending_it() {
    // This pins the charge-point rule independently of the compiler path: a
    // flag set between two charges refuses the next one before it changes any
    // counter.
    let flag = Arc::new(AtomicBool::new(false));
    let mut budget = ChainBudget::new(BudgetLimits::default());
    budget.observe_cancellation(Arc::clone(&flag));
    budget.charge_step().expect("the first step fits");
    flag.store(true, Ordering::Relaxed);
    let refused = budget.charge_step().expect_err("the next step is refused");
    assert_eq!(refused.kind, seal_supermacro::BudgetKind::Cancelled);
    assert_eq!(budget.steps_used(), 1);
}
