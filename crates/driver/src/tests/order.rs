//! The order the records keep: the order the source calls ran in.
//!
//! Every invocation goes through one queue, and the queue drains in submission
//! order. A report reads `supermacro_expansions` by index, so the index of a
//! record has to be its place in the call order, whatever the queue does with
//! the work.

use seal_diagnostics::SilentEmitter;
use seal_session::{Options, Session};

use crate::frontend::Lowered;
use crate::tests::support::lower_one;

/// A definition that expands its input.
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

#[test]
fn records_follow_the_call_order() {
    let session = session();
    let source = format!(
        "{PASSTHROUGH}func first() -> i32 {{ pass!(1) as i32 }}\n\
         func second() -> i32 {{ pass!(2) as i32 }}\n\
         func third() -> i32 {{ pass!(3) as i32 }}\n"
    );
    let lowered = lower(&session, &source, 1);
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let records = hir.supermacro_expansions();
    assert_eq!(records.len(), 3, "one invocation, one record");
    let starts: Vec<u32> = records
        .iter()
        .map(|record| record.call_path.lo().to_u32())
        .collect();
    let mut sorted = starts.clone();
    sorted.sort_unstable();
    assert_eq!(
        starts, sorted,
        "a record's index is its place in the call order"
    );
    assert_eq!(
        starts.len(),
        starts
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        "every call has its own record"
    );
}
