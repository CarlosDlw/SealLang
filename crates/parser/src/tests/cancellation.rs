//! Deterministic cancellation tests for the parser checkpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cancel::{CancellationToken, Cancelled};

use super::support::Fixture;

fn source() -> String {
    let mut text = String::new();
    for index in 0..40 {
        text.push_str(&format!(
            "func f{index}(value: i32) -> i32 {{ let x = value + {index}; x }}\n"
        ));
    }
    text
}

#[test]
fn cancellation_at_every_parser_checkpoint_stops_cleanly_and_next_parse_succeeds() {
    let source = source();
    let fixture = Fixture::new(&source);
    let lexed = seal_lexer::lex(&fixture.file, &fixture.dcx, &fixture.interner);
    let baseline = crate::parse(&lexed, &fixture.dcx, &fixture.interner);

    let seen = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&seen);
    let counter = CancellationToken::new().with_check_hook(move |count| {
        recorder.store(count, Ordering::Relaxed);
    });
    let result = counter.guard(|| crate::parse(&lexed, &fixture.dcx, &fixture.interner));
    assert!(result.is_ok(), "the uncancelled baseline parses");
    let total = seen.load(Ordering::Relaxed);
    assert!(
        total > 2,
        "the fixture reaches several parser checkpoints, saw {total}"
    );

    for threshold in 1..=total {
        let token = CancellationToken::new().cancel_after_checks(threshold);
        let result = token.guard(|| crate::parse(&lexed, &fixture.dcx, &fixture.interner));
        assert_eq!(
            result.err(),
            Some(Cancelled::Requested),
            "threshold {threshold} of {total}"
        );
    }

    let fresh = crate::parse(&lexed, &fixture.dcx, &fixture.interner);
    assert_eq!(
        fresh.program().items().len(),
        baseline.program().items().len()
    );
    fixture.assert_clean();
}
