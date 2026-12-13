//! What reuse shares: the streams of one invocation and the record it left.
//!
//! A memo entry is a cache, not a copy service. The front end lowers the tokens
//! the entry holds and pushes the record it returns, so a second lowering of the
//! same call must name the same allocations the first one did, and a build that
//! reports nothing must never render a printout.

use std::sync::Arc;

use seal_diagnostics::SilentEmitter;
use seal_session::{Options, Session};

use crate::frontend::Lowered;
use crate::tests::support::lower_one;

/// A definition that expands its input, with no declarative macro in the file.
const PASSTHROUGH: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// Creates a session that reports nothing to the terminal.
fn session() -> Session {
    Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
        .expect("the session is created")
}

/// Lowers `source`, requiring a HIR.
fn lower(session: &Session, source: &str, generation: u32) -> Lowered {
    lower_one(session, source, generation).expect("the program lowers")
}

/// Returns the first supermacro record of `lowered`.
fn only_record(lowered: &Lowered) -> Arc<seal_hir::SupermacroExpansion> {
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    hir.supermacro_expansions()
        .first()
        .cloned()
        .expect("the invocation is recorded")
}

/// One program with one call.
fn single_call() -> String {
    format!("{PASSTHROUGH}func main() -> i32 {{ pass!(1) as i32 }}\n")
}

#[test]
fn a_reused_expansion_shares_its_tokens_and_record() {
    let session = session();
    let source = single_call();
    let first = only_record(&lower(&session, &source, 1));

    // A comment changes the HIR without changing the invocation's inputs, so the
    // second lowering asks the same question and the memo answers it.
    let edited = format!("{source}// a note\n");
    let second = only_record(&lower(&session, &edited, 2));

    assert_eq!(
        first.output, second.output,
        "the reuse reports the same output"
    );
    assert!(
        Arc::ptr_eq(&first.tokens, &second.tokens),
        "a reuse lowers the run's own tokens instead of copying them"
    );
    assert!(
        Arc::strong_count(&first.tokens) >= 2,
        "one allocation serves the entry and the record the front end pushed"
    );
    assert!(
        Arc::ptr_eq(&first.provenance, &second.provenance),
        "a reuse reads the run's own origins instead of copying them"
    );
    assert!(
        Arc::ptr_eq(&first, &second),
        "a reuse pushes the record the entry holds, not a clone of it"
    );
}

#[test]
fn a_build_never_prints_an_expansion() {
    let session = session();
    let before = seal_hir::printed_count();
    let lowered = lower(&session, &single_call(), 1);
    let record = only_record(&lowered);
    let after_build = seal_hir::printed_count();
    assert_eq!(
        after_build, before,
        "a build reports nothing, so it formats no expansion"
    );

    // The counter is not stuck: the one consumer that shows the stream does
    // format it, and that is what the build spared.
    let text = record.printed(session.interner());
    assert!(!text.trim().is_empty(), "the invocation emitted a token");
    assert_eq!(
        seal_hir::printed_count(),
        after_build + 1,
        "asking for the report formats the expansion once"
    );
}
