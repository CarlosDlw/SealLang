//! Deterministic cancellation tests for the lexer checkpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cancel::{CancellationToken, Cancelled};

use super::support::Fixture;

fn source() -> String {
    let mut text = String::new();
    for index in 0..400 {
        text.push_str(&format!(
            "func f{index}(value: i32) -> i32 {{ value + {index} }}\n"
        ));
    }
    text
}

#[test]
fn cancellation_at_every_lexer_checkpoint_stops_cleanly_and_next_lex_succeeds() {
    let source = source();
    let fixture = Fixture::new(&source);
    let baseline = fixture.lex();

    let seen = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&seen);
    let counter = CancellationToken::new().with_check_hook(move |count| {
        recorder.store(count, Ordering::Relaxed);
    });
    let result = counter.guard(|| fixture.lex());
    assert!(result.is_ok(), "the uncancelled baseline lexes");
    let total = seen.load(Ordering::Relaxed);
    assert!(
        total > 2,
        "the fixture reaches several lexer checkpoints, saw {total}"
    );

    for threshold in 1..=total {
        let token = CancellationToken::new().cancel_after_checks(threshold);
        let result = token.guard(|| fixture.lex());
        assert_eq!(
            result.err(),
            Some(Cancelled::Requested),
            "threshold {threshold} of {total}"
        );
    }

    let fresh = fixture.lex();
    assert_eq!(fresh.tokens.len(), baseline.tokens.len());
    assert_eq!(fresh.trivia.len(), baseline.trivia.len());
    fixture.assert_clean();
}
