//! Deterministic cancellation tests for HIR lowering checkpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cancel::{CancellationToken, Cancelled};

use super::support::Fixture;

fn source() -> String {
    let mut text = String::new();
    for index in 0..6 {
        text.push_str(&format!(
            "struct S{index} {{ value: i32 }}\n\
             func f{index}(input: S{index}) -> i32 {{\n\
               let local = input.value + {index};\n\
               if local > 0 {{ local }} else {{ 0 }}\n\
             }}\n"
        ));
    }
    text
}

#[test]
fn cancellation_at_every_hir_checkpoint_stops_cleanly_and_next_lower_succeeds() {
    let fixture = Fixture::new(&source());
    let baseline = fixture.lower();

    let seen = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&seen);
    let counter = CancellationToken::new().with_check_hook(move |count| {
        recorder.store(count, Ordering::Relaxed);
    });
    let result = counter.guard(|| fixture.lower());
    assert!(result.is_ok(), "the uncancelled baseline lowers");
    let total = seen.load(Ordering::Relaxed);
    assert!(
        total > 2,
        "the fixture reaches several HIR checkpoints, saw {total}"
    );

    for threshold in 1..=total {
        let token = CancellationToken::new().cancel_after_checks(threshold);
        let result = token.guard(|| fixture.lower());
        assert_eq!(
            result.err(),
            Some(Cancelled::Requested),
            "threshold {threshold} of {total}"
        );
    }

    let fresh = fixture.lower();
    assert_eq!(fresh.bodies().len(), baseline.bodies().len());
    fixture.assert_clean();
}
