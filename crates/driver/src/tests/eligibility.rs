//! Which definitions the parallel phase may schedule away from the pass.
//!
//! A definition is parallel-safe when its unit calls no `query.*`, `expand.*` or
//! `context.*` operation. The predicate is computed once, when the definition
//! compiles, and travels on the invocation's record; these tests prove both
//! answers reach the boundary through a real lowering.

use seal_diagnostics::SilentEmitter;
use seal_session::{Options, Session};

use crate::frontend::Lowered;
use crate::tests::support::lower_one;

/// A definition that only reads its input and emits it back.
const PASSTHROUGH: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// A definition that asks the front end about a type.
const ASKS: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};
use std::supermacro::raw::query_resolve_type;

@supermacro(capabilities(query))
func asks(input: Invocation) -> Outcome<Expr> {
  let _ = query_resolve_type(0);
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

/// Returns the parallel-safety the single record of `lowered` carries.
fn parallel_safe(source: &str) -> bool {
    let session = session();
    let lowered = lower(&session, source, 1);
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let records = hir.supermacro_expansions();
    assert_eq!(records.len(), 1, "one invocation, one record");
    records[0].parallel_safe
}

#[test]
fn a_definition_that_only_emits_is_parallel_safe() {
    let source = format!("{PASSTHROUGH}func main() -> i32 {{ pass!(1) as i32 }}\n");
    assert!(
        parallel_safe(&source),
        "a unit that reads its input and emits it needs nothing from the pass"
    );
}

#[test]
fn a_definition_that_queries_the_front_end_is_not_parallel_safe() {
    let source = format!("{ASKS}func main() -> i32 {{ asks!(1) as i32 }}\n");
    assert!(
        !parallel_safe(&source),
        "a unit that asks the pass about a type cannot leave it"
    );
}
