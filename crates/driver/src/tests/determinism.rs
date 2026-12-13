//! Determinism of the expansion report across sessions and across a warm memo.
//!
//! A cold session and a warm one must describe the same program. The memo may
//! change how much work happened (`executed`, `hits`, `backdated`), never what
//! the program produced: tokens, contexts, diagnostics, fingerprints, and record
//! order are properties of the source.

use std::sync::Arc;

use seal_diagnostics::SilentEmitter;
use seal_expand::ContextSnapshot;
use seal_hir::{ExpansionOrigin, Hir, SupermacroExpansion};
use seal_session::{Options, Session};
use serde_json::Value;

use crate::expand_json::{Baseline, Target, expand_json};
use crate::frontend::Lowered;
use crate::tests::support::{capture_session, lower_one};

/// A warning-producing macro that expands a nested macro first.
const NESTED: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome, partial};

@supermacro
func inner(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
  let _ = inner!(1);
  partial(Expansion::of(input.tokens()), \"a rough expansion\")
}

";

/// One program with a nested call, a warning, and captured tokens.
fn program() -> String {
    format!("{NESTED}func main() -> i32 {{ outer!(2) as i32 }}\n")
}

/// Creates a session that reports nothing to the terminal.
fn session() -> Session {
    Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
        .expect("the session is created")
}

/// Lowers `source`, requiring a HIR.
fn lower(session: &Session, source: &str, generation: u32) -> Lowered {
    lower_one(session, source, generation).expect("the program lowers")
}

/// Returns the parsed `expand.v1` document of one lowered program.
fn document(session: &Session, baseline: &Baseline, lowered: &Lowered) -> Value {
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let target = Target::of(&hir);
    let text = expand_json(session, &hir, baseline, &target, None);
    serde_json::from_str(&text).expect("the document is one JSON value")
}

/// Returns the first supermacro record of `hir`.
fn only_record(hir: &Hir) -> Arc<SupermacroExpansion> {
    hir.supermacro_expansions()
        .first()
        .cloned()
        .expect("the invocation is recorded")
}

/// Returns the context a record names, as the report would print it.
fn context_of(hir: &Hir, record: &SupermacroExpansion) -> ContextSnapshot {
    hir.contexts()
        .iter()
        .find(|context| context.context as usize == record.context.index())
        .cloned()
        .expect("the record's context is in its own table")
}

/// Returns a record's provenance without file identities.
fn origins(record: &SupermacroExpansion) -> Vec<(u32, u8, u32, u32)> {
    record
        .provenance
        .iter()
        .map(|entry| {
            let (kind, span) = match entry.origin {
                ExpansionOrigin::Source(span) => (0, span),
                ExpansionOrigin::Expanded { span, .. } => (1, span),
                ExpansionOrigin::Contextual { span, .. } => (2, span),
            };
            (entry.token, kind, span.lo().to_u32(), span.hi().to_u32())
        })
        .collect()
}

/// Zeroes the counters a warm memo is allowed to change.
fn neutral_stats(document: &Value) -> Value {
    let mut stats = document["stats"].clone();
    for field in ["executed", "hits", "backdated"] {
        stats[field] = Value::from(0);
    }
    stats
}

#[test]
fn two_fresh_sessions_produce_the_same_document() {
    let source = program();
    let rendered = || {
        let session = session();
        let baseline = Baseline::capture(&session);
        let lowered = lower(&session, &source, 1);
        let hir = lowered.hir.lock().expect("the HIR is not poisoned");
        let target = Target::of(&hir);
        expand_json(&session, &hir, &baseline, &target, None)
    };
    assert_eq!(
        rendered(),
        rendered(),
        "two fresh sessions print the same bytes, statistics included"
    );
}

#[test]
fn a_warm_session_produces_the_same_tokens() {
    let session = session();
    let source = program();
    let first = lower(&session, &source, 1);
    let first_record = {
        let hir = first.hir.lock().expect("the HIR is not poisoned");
        only_record(&hir)
    };

    session.diag().reset();
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let second_record = {
        let hir = second.hir.lock().expect("the HIR is not poisoned");
        only_record(&hir)
    };

    assert_eq!(
        first_record.printed(session.interner()),
        second_record.printed(session.interner())
    );
    assert_eq!(first_record.output, second_record.output);
    assert_eq!(
        origins(&first_record),
        origins(&second_record),
        "every token points at the same place, in the same order"
    );
    assert_eq!(first_record.depth, second_record.depth);
}

#[test]
fn a_warm_session_produces_the_same_contexts() {
    let session = session();
    let source = program();
    let first = lower(&session, &source, 1);
    let (first_record, first_context) = {
        let hir = first.hir.lock().expect("the HIR is not poisoned");
        let record = only_record(&hir);
        let context = context_of(&hir, &record);
        (record, context)
    };

    session.diag().reset();
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let (second_record, second_context) = {
        let hir = second.hir.lock().expect("the HIR is not poisoned");
        let record = only_record(&hir);
        let context = context_of(&hir, &record);
        (record, context)
    };

    assert_eq!(first_record.context, second_record.context);
    assert_eq!(
        first_context, second_context,
        "the same marks, scopes, and definition sites, in the same order"
    );
}

#[test]
fn a_warm_session_produces_the_same_diagnostics() {
    let (session, capture) = capture_session();
    let source = program();
    let _ = lower(&session, &source, 1);
    let first: Vec<String> = capture
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert_eq!(first.len(), 1, "the macro reports one warning");

    session.diag().reset();
    let before = capture.diagnostics().len();
    let edited = format!("{source}// a note\n");
    let _ = lower(&session, &edited, 2);
    let second: Vec<String> = capture
        .diagnostics()
        .into_iter()
        .skip(before)
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert_eq!(
        first, second,
        "the cached expansion replays its diagnostics once, unchanged"
    );
}

#[test]
fn a_warm_session_produces_the_same_fingerprints() {
    let session = session();
    let source = program();
    let first = lower(&session, &source, 1);
    let first_record = {
        let hir = first.hir.lock().expect("the HIR is not poisoned");
        only_record(&hir)
    };

    session.diag().reset();
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let second_record = {
        let hir = second.hir.lock().expect("the HIR is not poisoned");
        only_record(&hir)
    };

    assert_eq!(first_record.arguments, second_record.arguments);
    assert_eq!(first_record.target, second_record.target);
    assert_eq!(first_record.output, second_record.output);
    assert_eq!(
        first_record.query_fingerprint, second_record.query_fingerprint,
        "the semantic questions and answers are unchanged"
    );
}

#[test]
fn memo_state_changes_only_the_counters() {
    let session = session();
    let source = program();
    let first_baseline = Baseline::capture(&session);
    let first = lower(&session, &source, 1);
    let first_document = document(&session, &first_baseline, &first);

    let second_baseline = Baseline::capture(&session);
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let second_document = document(&session, &second_baseline, &second);

    assert_eq!(
        first_document["records"], second_document["records"],
        "the memo does not change a record"
    );
    assert_eq!(
        first_document["contexts"], second_document["contexts"],
        "the memo does not change a context"
    );
    assert_eq!(
        neutral_stats(&first_document),
        neutral_stats(&second_document),
        "only executed, hits, and backdated may differ"
    );
    assert_eq!(first_document["stats"]["executed"], 2);
    assert_eq!(second_document["stats"]["executed"], 0);
    assert_eq!(second_document["stats"]["hits"], 2);
}

#[test]
fn record_order_does_not_depend_on_the_memo() {
    let session = session();
    let source = format!("{NESTED}func main() -> i32 {{ (outer!(2) + outer!(3)) as i32 }}\n");
    let first_baseline = Baseline::capture(&session);
    let first = lower(&session, &source, 1);
    let first_document = document(&session, &first_baseline, &first);

    let second_baseline = Baseline::capture(&session);
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let second_document = document(&session, &second_baseline, &second);

    let order = |document: &Value| -> Vec<u32> {
        document["records"]
            .as_array()
            .expect("the document lists records")
            .iter()
            .map(|record| {
                record["call"]["start"]["offset"]
                    .as_u64()
                    .expect("every record has a call offset") as u32
            })
            .collect()
    };
    assert_eq!(
        order(&first_document),
        order(&second_document),
        "records stay sorted by file, offset, and sequence"
    );
}
