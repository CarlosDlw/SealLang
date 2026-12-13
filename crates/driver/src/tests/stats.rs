//! `expand.v1.stats`: what one program's lowering cost, and how it is counted.
//!
//! The statistics are a per-program delta plus facts derived from the records,
//! so a warm session and a cold one report the same program: only `executed`,
//! `hits`, and `backdated` may differ, and only in the way the memo explains.

use seal_diagnostics::SilentEmitter;
use seal_session::{Options, Session};
use serde_json::Value;

use crate::expand_json::{Baseline, ProgramStats, Target, expand_json};
use crate::frontend::Lowered;
use crate::tests::support::lower_one;

/// The contract types and the definition a single call case uses.
const PASSTHROUGH: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// A definition whose body expands another definition.
const NESTED: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func inner(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
  let _ = inner!(1);
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// A supermacro written inside a declarative expansion.
const WRAPPED: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

macro wrap -> expr { () => pass!(1) }

";

/// A macro body that expands another definition programmatically.
const FANOUT: &str = "\
use std::supermacro::{Expansion, Expr, ExpandError, Invocation, Outcome, Path, expand, failed, resolve_macro};

@supermacro
func leaf(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

@supermacro
func parent(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(target, quote_text(\"1\"), Option::None);
  match attempt {
    Result::Ok(produced) => Outcome::Ok(produced),
    Result::Err(error) => failed(error.message()),
  }
}

";

/// A definition that refuses its invocation.
const REFUSAL: &str = "\
use std::supermacro::{Expr, Invocation, Outcome, failed};

@supermacro
func refuse(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  failed(\"not today\")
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

/// Returns the parsed document of one lowered program.
fn document(session: &Session, baseline: &Baseline, lowered: &Lowered) -> Value {
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let target = Target::of(&hir);
    let text = expand_json(session, &hir, baseline, &target, None);
    serde_json::from_str(&text).expect("the document is one JSON value")
}

/// Returns the document's `stats` object.
fn stats(session: &Session, baseline: &Baseline, lowered: &Lowered) -> Value {
    document(session, baseline, lowered)["stats"].clone()
}

/// Returns a field of the `stats` object as a number.
fn count(stats: &Value, field: &str) -> u64 {
    stats[field]
        .as_u64()
        .unwrap_or_else(|| panic!("stats.{field} is a number: {stats}"))
}

/// One program with one call and its source.
fn single_call() -> String {
    format!("{PASSTHROUGH}func main() -> i32 {{ pass!(1) as i32 }}\n")
}

#[test]
fn executed_and_hits_are_counted() {
    let session = session();
    let source = single_call();

    let first_baseline = Baseline::capture(&session);
    let first = lower(&session, &source, 1);
    let first_stats = stats(&session, &first_baseline, &first);
    assert_eq!(count(&first_stats, "executed"), 1, "the call ran once");
    assert_eq!(count(&first_stats, "hits"), 0);

    // A comment changes the HIR without changing the invocation's inputs, so the
    // second lowering asks the same question and the memo answers it.
    let edited = format!("{source}// a note\n");
    let second_baseline = Baseline::capture(&session);
    let second = lower(&session, &edited, 2);
    let second_stats = stats(&session, &second_baseline, &second);
    assert_eq!(
        count(&second_stats, "executed"),
        0,
        "the expansion was reused"
    );
    assert_eq!(count(&second_stats, "hits"), 1);
}

#[test]
fn the_document_reports_the_program_delta() {
    let session = session();
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &single_call(), 1);

    let document = document(&session, &baseline, &lowered);
    let stats = &document["stats"];
    for field in [
        "executed",
        "hits",
        "backdated",
        "evicted",
        "resident_bytes",
        "chains",
        "max_depth",
        "max_expansions",
    ] {
        assert!(
            stats.get(field).is_some_and(Value::is_u64),
            "the statistics report {field}: {document}"
        );
    }
    assert_eq!(count(stats, "executed"), 1);
    assert_eq!(count(stats, "chains"), 1, "one top-level call, one chain");
    assert_eq!(count(stats, "max_depth"), 0, "a top-level call is depth 0");
    assert_eq!(
        count(stats, "max_expansions"),
        1,
        "one invocation counts itself"
    );
}

#[test]
fn a_second_program_does_not_inherit_the_first_counters() {
    let session = session();
    let source = single_call();
    let first_baseline = Baseline::capture(&session);
    let _ = lower(&session, &source, 1);

    let edited = format!("{source}// a note\n");
    let second_baseline = Baseline::capture(&session);
    let second = lower(&session, &edited, 2);

    let second_stats = stats(&session, &second_baseline, &second);
    assert_eq!(
        count(&second_stats, "executed"),
        0,
        "the second program reports its own work: {second_stats}"
    );
    assert_eq!(count(&second_stats, "hits"), 1);
    assert_eq!(
        count(&second_stats, "chains"),
        1,
        "chain counters are a property of the program"
    );
    let first_stats = stats(&session, &first_baseline, &second);
    assert_eq!(
        count(&first_stats, "executed"),
        1,
        "measuring from the first baseline reports the whole session"
    );
}

#[test]
fn depth_is_the_syntactic_nesting() {
    let session = session();
    let source = format!("{WRAPPED}func main() -> i32 {{ wrap!() as i32 }}\n");
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &source, 1);

    let document = document(&session, &baseline, &lowered);
    let mut depths: Vec<u64> = document["records"]
        .as_array()
        .expect("the document lists records")
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .map(|record| record["depth"].as_u64().unwrap_or(u64::MAX))
        .collect();
    depths.sort_unstable();
    assert_eq!(
        depths,
        [1],
        "a call written inside a declarative expansion is one level deep: {document}"
    );
    assert_eq!(count(&document["stats"], "max_depth"), 1);
}

#[test]
fn chains_count_distinct_chain_identities() {
    let session = session();
    let source = format!("{PASSTHROUGH}func main() -> i32 {{ (pass!(1) + pass!(2)) as i32 }}\n");
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &source, 1);

    let stats = stats(&session, &baseline, &lowered);
    assert_eq!(count(&stats, "chains"), 2, "two top-level calls: {stats}");
    assert_eq!(count(&stats, "max_depth"), 0);
}

#[test]
fn a_declarative_expansion_does_not_add_a_chain() {
    // The call is written inside `wrap!`, so it is one level deep and still the
    // root of its own chain. Counting depth-zero records would report no chain.
    let session = session();
    let source = format!("{WRAPPED}func main() -> i32 {{ wrap!() as i32 }}\n");
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &source, 1);

    let stats = stats(&session, &baseline, &lowered);
    assert_eq!(count(&stats, "chains"), 1, "one call, one chain: {stats}");
    assert_eq!(count(&stats, "max_depth"), 1);
}

#[test]
fn max_expansions_is_the_widest_record() {
    let session = session();
    let source = format!("{FANOUT}func main() -> i32 {{ parent!(leaf) as i32 }}\n");
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &source, 1);

    let stats = stats(&session, &baseline, &lowered);
    assert_eq!(
        count(&stats, "max_expansions"),
        2,
        "the parent record counts itself and the call its body made: {stats}"
    );
    assert_eq!(
        count(&stats, "chains"),
        1,
        "the programmatic run is the parent's chain, not a second one: {stats}"
    );
}

#[test]
fn resident_bytes_matches_the_memo() {
    let session = session();
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &single_call(), 1);

    let stats = stats(&session, &baseline, &lowered);
    assert!(
        count(&stats, "resident_bytes") > 0,
        "the record is retained"
    );
    assert_eq!(
        count(&stats, "resident_bytes"),
        session.queries().resident_bytes(),
        "the document reports the table's own level"
    );
}

#[test]
fn evictions_are_counted() {
    let session = session();
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &single_call(), 1);
    let records = lowered
        .hir
        .lock()
        .expect("the HIR is not poisoned")
        .supermacro_expansions()
        .len();
    assert!(records > 0);

    // Dropping the budget to zero evicts every weighted record, which is exactly
    // the pressure a constrained build applies; the document must count it.
    session.queries().set_retained_budget(0);

    let stats = stats(&session, &baseline, &lowered);
    assert_eq!(
        count(&stats, "evicted"),
        records as u64,
        "every weighted record was evicted"
    );
    assert_eq!(count(&stats, "resident_bytes"), 0);
}

#[test]
fn a_failed_chain_is_counted() {
    let session = session();
    let source = format!("{REFUSAL}func main() -> i32 {{ refuse!(1) as i32 }}\n");
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &source, 1);

    let document = document(&session, &baseline, &lowered);
    let records = document["records"]
        .as_array()
        .expect("the document lists records");
    assert_eq!(records.len(), 1, "a refusal still has its record");
    assert_eq!(records[0]["failed"], true);
    assert_eq!(count(&document["stats"], "chains"), 1);
    assert_eq!(count(&document["stats"], "max_depth"), 0);
}

#[test]
fn the_stats_object_is_deterministic_across_runs() {
    let source = format!("{NESTED}func main() -> i32 {{ outer!(2) as i32 }}\n");
    let rendered = |source: &str| {
        let session = session();
        let baseline = Baseline::capture(&session);
        let lowered = lower(&session, source, 1);
        let hir = lowered.hir.lock().expect("the HIR is not poisoned");
        let target = Target::of(&hir);
        expand_json(&session, &hir, &baseline, &target, None)
    };

    assert_eq!(
        rendered(&source),
        rendered(&source),
        "two fresh sessions print the same bytes"
    );
}

#[test]
fn the_program_stats_measure_the_same_document() {
    let session = session();
    let baseline = Baseline::capture(&session);
    let lowered = lower(&session, &single_call(), 1);

    let measured = {
        let hir = lowered.hir.lock().expect("the HIR is not poisoned");
        ProgramStats::measure(
            &session,
            &baseline,
            hir.supermacro_expansions().iter().map(|record| &**record),
        )
    };
    // The lock is released before the document is rendered: it takes the same
    // mutex, and a `std::sync::Mutex` is not reentrant.
    let document = document(&session, &baseline, &lowered);
    assert_eq!(
        count(&document["stats"], "executed"),
        measured.executed,
        "the document and the measurement are one value"
    );
}
