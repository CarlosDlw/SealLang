//! What eviction must not change: the expansion and the diagnostics it reported.
//!
//! Retained records are a cache, not a source of truth. A program whose expansion
//! was evicted recomputes it, and the recomputation must produce the same tokens,
//! record, and diagnostics, in the same order, once each.

use seal_diagnostics::SilentEmitter;
use seal_hir::{ExpansionOrigin, SupermacroExpansion};
use seal_session::{Options, Session};

use crate::frontend::Lowered;
use crate::tests::support::lower_one;

/// A definition that expands its input, reporting a warning with it.
const WARNED: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome, partial};

@supermacro
func coarse(input: Invocation) -> Outcome<Expr> {
  partial(Expansion::of(input.tokens()), \"a rough expansion\")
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

/// Returns each token's origin as `(token, kind, start, end)`.
///
/// A second load of an edited file is a new generation with its own `FileId`, so
/// two lowerings of one text carry unequal spans even though they name the same
/// place. The offsets and the kind are what the program says; the file identity
/// is the build's.
fn origins(record: &SupermacroExpansion) -> Vec<(u32, u8, u32, u32)> {
    record
        .provenance
        .iter()
        .map(|entry| {
            let (kind, span) = match entry.origin {
                ExpansionOrigin::Source(span) => (0u8, span),
                ExpansionOrigin::Expanded { span, .. } => (1, span),
                ExpansionOrigin::Contextual { span, .. } => (2, span),
            };
            (entry.token, kind, span.lo().to_u32(), span.hi().to_u32())
        })
        .collect()
}

#[test]
fn recomputation_after_eviction_is_byte_identical() {
    let session = session();
    let source = format!("{WARNED}func main() -> i32 {{ coarse!(7 + 2) as i32 }}\n");
    let first = lower(&session, &source, 1);
    let first_record = {
        let hir = first.hir.lock().expect("the HIR is not poisoned");
        hir.supermacro_expansions()
            .first()
            .cloned()
            .expect("the invocation is recorded")
    };

    // No retained record survives, so the next lowering has to recompute.
    session.queries().set_retained_budget(0);
    session.diag().reset();
    let edited = format!("{source}// a note\n");
    let second = lower(&session, &edited, 2);
    let second_record = {
        let hir = second.hir.lock().expect("the HIR is not poisoned");
        hir.supermacro_expansions()
            .first()
            .cloned()
            .expect("the invocation is recorded")
    };

    assert_eq!(
        first_record.output, second_record.output,
        "the recomputation emits the same tokens"
    );
    assert_eq!(
        first_record.printed(session.interner()),
        second_record.printed(session.interner()),
        "the printed stream is identical"
    );
    assert_eq!(first_record.arguments, second_record.arguments);
    assert_eq!(first_record.depth, second_record.depth);
    assert_eq!(first_record.failed, second_record.failed);
    assert_eq!(
        origins(&first_record),
        origins(&second_record),
        "every token points at the same place, in the same order"
    );
    let expansions = session
        .queries()
        .stats()
        .by_kind
        .get(&seal_query::QueryKind::MacroExpansion)
        .cloned()
        .unwrap_or_default();
    assert_eq!(expansions.misses, 2, "the evicted expansion was recomputed");
    assert_eq!(expansions.hits, 0);
}

#[test]
fn recomputation_replays_its_diagnostics_once() {
    let session = session();
    let source = format!("{WARNED}func main() -> i32 {{ coarse!(1) as i32 }}\n");
    let _ = lower(&session, &source, 1);
    assert_eq!(
        session.diag().warning_count(),
        1,
        "the run reported its warning once"
    );

    session.queries().set_retained_budget(0);
    session.diag().reset();
    let edited = format!("{source}// a note\n");
    let _ = lower(&session, &edited, 2);

    assert_eq!(
        session.diag().warning_count(),
        1,
        "a recomputed expansion reports its warning once, not twice"
    );
}
