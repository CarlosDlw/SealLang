//! Deterministic cancellation tests for name-resolution and type-checking checkpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cancel::{CancellationToken, Cancelled};

use super::support::{Fixture, assert_invariants};

fn source() -> String {
    let mut text = String::new();
    for index in 0..6 {
        text.push_str(&format!(
            "struct S{index} {{ value: i32 }}\n\
             func f{index}(input: S{index}) -> i32 {{\n\
               let first = input.value + {index};\n\
               let second = if first > 0 {{ first }} else {{ 0 }};\n\
               match second {{ 0 => 1, other => other + 1 }}\n\
             }}\n"
        ));
    }
    text
}

#[test]
fn cancellation_at_every_typeck_checkpoint_stops_cleanly_and_next_check_succeeds() {
    let fixture = Fixture::new(&source());
    let (baseline_hir, baseline_results) = fixture.check(64);

    let seen = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&seen);
    let counter = CancellationToken::new().with_check_hook(move |count| {
        recorder.store(count, Ordering::Relaxed);
    });
    let result = counter.guard(|| fixture.check(64));
    assert!(result.is_ok(), "the uncancelled baseline checks");
    let total = seen.load(Ordering::Relaxed);
    assert!(
        total > 2,
        "the fixture reaches several type-checker checkpoints, saw {total}"
    );

    for threshold in 1..=total {
        let token = CancellationToken::new().cancel_after_checks(threshold);
        let result = token.guard(|| fixture.check(64));
        assert_eq!(
            result.err(),
            Some(Cancelled::Requested),
            "threshold {threshold} of {total}"
        );
    }

    let (fresh_hir, fresh_results) = fixture.check(64);
    assert_eq!(fresh_hir.bodies().len(), baseline_hir.bodies().len());
    let _ = baseline_results;
    assert_invariants(&fixture, &fresh_hir, &fresh_results);
    fixture.assert_clean();
}
