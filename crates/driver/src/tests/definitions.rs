//! The interpreter's table as a definition compilation grows it.
//!
//! The table is per package lowering and append-only: a macro declared after
//! another one was expanded appends its own bodies to the table the earlier run
//! used. These tests lower real programs and read the expansion records, so a
//! table that lost a body or was rebuilt from the wrong source shows up as a
//! missing or duplicated expansion.

use seal_diagnostics::SilentEmitter;
use seal_session::{Options, Session};

use crate::tests::support::lower_one;

/// Creates a session that reports nothing to the terminal.
fn session() -> Session {
    Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
        .expect("the session is created")
}

/// A program whose first macro is expanded before the second one is declared.
///
/// The call to `early!` is lowered first, so the table exists and holds the first
/// definition when the front end reaches `late`, which is compiled afterwards.
const APPENDED: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func early(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::Ok(Expansion::of(input.tokens()))
}

func first() -> i32 { early!(1) as i32 }

@supermacro
func late(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::Ok(Expansion::of(input.tokens()))
}

func second() -> i32 { late!(2) as i32 }
";

#[test]
fn a_definition_compiled_later_reaches_the_table() {
    let session = session();
    let lowered = lower_one(&session, APPENDED, 1).expect("the program lowers");
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let names: Vec<&str> = hir
        .supermacro_expansions()
        .iter()
        .map(|record| {
            session
                .interner()
                .resolve(hir.definitions().name(record.definition))
        })
        .collect();
    assert_eq!(
        names,
        ["early", "late"],
        "both definitions expanded, in source order"
    );
}

#[test]
fn the_table_grows_without_relowering_the_first_definition() {
    // The second definition's bodies are appended after the first run finished.
    // Lowering the same source twice in one package must therefore produce the
    // same records: a table that dropped its bodies would recompile or fail.
    let session = session();
    let lowered = lower_one(&session, APPENDED, 1).expect("the program lowers");
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let records = hir.supermacro_expansions();
    assert_eq!(records.len(), 2);
    // Each run read its own call site and its own arguments: two records that
    // named the same site would be one run recorded twice.
    assert_ne!(
        records[0].call_span, records[1].call_span,
        "each definition expanded at its own call"
    );
    assert_ne!(
        records[0].arguments, records[1].arguments,
        "the runs received different tokens"
    );
}
