//! Query-backed per-body type checking and MIR lowering.
//!
//! Declarations are checked once per HIR unit. Each non-closure body then has
//! its own query with three dependencies: the HIR unit, the declarations table,
//! and an input containing that body's HIR fingerprint. A body edit changes its
//! own input; the HIR value is recomputed (and backdated), while a body whose
//! nodes and spans are unchanged keeps its checked tree and MIR. The fingerprint
//! covers spans, so an edit that moves a later body invalidates it too: replaying
//! a result whose spans belong to another source generation would report its
//! diagnostics at stale offsets.
//!
//! The fingerprints are semantic identities, not timestamps: a body result is
//! identified by its source text and the declarations fingerprint, and MIR by
//! that result. A signature edit therefore invalidates dependent bodies even
//! when their own text did not change.

use std::sync::Arc;

use seal_diagnostics::DiagCtxt;
use seal_hash::{Fingerprint, stable_hash_of};
use seal_hir::{BodyId, Hir};
use seal_mir::Body;
use seal_query::{Dependency, InputKind, QueryError, QueryKey, QueryKind, QueryOutput};
use seal_session::Session;
use seal_typeck::TypeckResults;

use crate::query_cache::{self, Cached};

/// The shared declarations computed for one HIR unit.
pub(crate) struct Declarations {
    /// Signatures and extern declarations.
    pub(crate) results: Arc<TypeckResults>,
    /// The query stamp used by body queries.
    pub(crate) dependency: Dependency,
    /// The declarations' semantic fingerprint.
    pub(crate) fingerprint: Fingerprint,
}

/// The shared inputs of every body query in one unit.
pub(crate) struct BodyUnit<'a> {
    /// The session owning the query database.
    pub(crate) session: &'a Session,
    /// Stable identity of the HIR unit.
    pub(crate) unit_key: &'a str,
    /// The unit's HIR.
    pub(crate) hir: &'a Hir,
    /// The HIR query stamp every body depends on.
    pub(crate) hir_dependency: Dependency,
    /// The shared declarations table.
    pub(crate) declarations: &'a Declarations,
}

/// Type-checks the declarations of `hir` once.
pub(crate) fn declarations(
    session: &Session,
    unit_key: &str,
    hir: &Hir,
    hir_dependency: Dependency,
) -> Option<Declarations> {
    let width = session.target().pointer_width();
    let key = QueryKey::new(
        QueryKind::Signature,
        format!("declarations:{unit_key}:{width}"),
    );
    let output = session.queries().query_with_retained(
        key.clone(),
        [hir_dependency],
        |_| crate::memory::declarations_bytes(hir),
        || {
            let ((results, const_fingerprint), diagnostics) =
                query_cache::with_diagnostics(session, |dcx| {
                    let silent = DiagCtxt::new(
                        Box::new(seal_diagnostics::SilentEmitter::new()),
                        Arc::clone(session.source_map()),
                    );
                    let structural = seal_typeck::check_declarations_structural(
                        hir,
                        &silent,
                        session.interner(),
                        width,
                    );
                    let query = seal_const_query::ConstQuery::new(
                        hir,
                        dcx,
                        session.interner(),
                        width,
                        &structural,
                    );
                    let results = seal_typeck::check_declarations_with_evaluator(
                        hir,
                        dcx,
                        session.interner(),
                        width,
                        &query,
                    );
                    (results, query.fingerprint())
                });
            let fingerprint = stable_hash_of(&(
                seal_typeck::declarations_fingerprint(&results),
                const_fingerprint,
                width,
                session.options().target_fingerprint(),
            ));
            Ok(QueryOutput::new(
                Cached::new(Arc::new(results), diagnostics),
                fingerprint,
            ))
        },
    );
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            report(session, &error, "declarations");
            return None;
        }
    };
    query_cache::replay(session, output.value());
    if !output.executed() {
        // Reusing the declarations result skips its prepare pass, but HIR
        // lowering rebuilt aggregate fields from syntax in the reused arena.
        // Restore normalized fields before bodies, MIR, or mono read them.
        let silent = DiagCtxt::new(
            Box::new(seal_diagnostics::SilentEmitter::new()),
            Arc::clone(session.source_map()),
        );
        let const_query = seal_const_query::ConstQuery::new(
            hir,
            &silent,
            session.interner(),
            width,
            &output.value().value,
        );
        seal_typeck::normalize_aggregate_fields(
            hir,
            &silent,
            session.interner(),
            width,
            &output.value().value,
            &const_query,
        );
    }
    let dependency = match session.queries().query_dependency(&key) {
        Ok(dependency) => dependency,
        Err(error) => {
            report(session, &error, "declarations");
            return None;
        }
    };
    Some(Declarations {
        results: Arc::clone(&output.value().value),
        dependency,
        fingerprint: output.fingerprint(),
    })
}

/// Type-checks one non-closure body.
pub(crate) fn typeck_body(
    unit: &BodyUnit<'_>,
    body: BodyId,
    query: &seal_const_query::ConstQuery<'_>,
) -> Option<(TypeckResults, Dependency)> {
    let session = unit.session;
    let width = session.target().pointer_width();
    let structure = body_structure(unit.hir, body);
    let body_input = match session.queries().set_input(
        InputKind::Source,
        format!("body:{}:{width}:{}", unit.unit_key, body.index()),
        structure.as_u128().to_be_bytes(),
    ) {
        Ok(input) => input,
        Err(error) => {
            report(session, &error, "typeck-body");
            return None;
        }
    };
    let body_dependency = match session.queries().input_dependency(body_input) {
        Ok(dependency) => dependency,
        Err(error) => {
            report(session, &error, "typeck-body");
            return None;
        }
    };
    let key = QueryKey::new(
        QueryKind::TypeckBody,
        format!("typeck-body:{}:{width}:{}", unit.unit_key, body.index()),
    );
    let output = session.queries().query_with_retained(
        key.clone(),
        [
            unit.hir_dependency.clone(),
            unit.declarations.dependency.clone(),
            body_dependency,
        ],
        |_| crate::memory::typeck_body_bytes(unit.hir, body),
        || {
            let (results, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                seal_typeck::check_body_with_evaluator(
                    unit.hir,
                    dcx,
                    session.interner(),
                    session.target().pointer_width(),
                    &unit.declarations.results,
                    body,
                    query,
                )
            });
            let fingerprint = stable_hash_of(&(
                unit.declarations.fingerprint,
                structure,
                query.fingerprint(),
                width,
                session.options().target_fingerprint(),
            ));
            Ok(QueryOutput::new(
                Cached::new(results, diagnostics),
                fingerprint,
            ))
        },
    );
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            report(session, &error, "typeck-body");
            return None;
        }
    };
    query_cache::replay(session, output.value());
    let dependency = match session.queries().query_dependency(&key) {
        Ok(dependency) => dependency,
        Err(error) => {
            report(session, &error, "typeck-body");
            return None;
        }
    };
    Some((output.value().value.clone(), dependency))
}

/// Lowers one checked body to MIR.
pub(crate) fn mir_body(
    unit: &BodyUnit<'_>,
    body: BodyId,
    typeck: &TypeckResults,
    typeck_dependency: Dependency,
) -> Option<(Body, Dependency)> {
    let session = unit.session;
    let width = session.target().pointer_width();
    let structure = body_structure(unit.hir, body);
    let fingerprint = stable_hash_of(&(
        structure,
        typeck_dependency.fingerprint(),
        width,
        session.options().target_fingerprint(),
    ));
    let key = QueryKey::new(
        QueryKind::MirBody,
        format!("mir-body:{}:{width}:{}", unit.unit_key, body.index()),
    );
    let output = session.queries().query_with_retained(
        key.clone(),
        [
            unit.hir_dependency.clone(),
            unit.declarations.dependency.clone(),
            typeck_dependency,
        ],
        |_| crate::memory::mir_body_bytes(unit.hir, body),
        || {
            let lowered = seal_mir::lower_body_with_declarations(
                unit.hir,
                typeck,
                &unit.declarations.results,
                &unit.hir.bodies()[body],
            );
            Ok(QueryOutput::new(
                Cached::new(lowered, Vec::new()),
                fingerprint,
            ))
        },
    );
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            report(session, &error, "mir-body");
            return None;
        }
    };
    let dependency = match session.queries().query_dependency(&key) {
        Ok(dependency) => dependency,
        Err(error) => {
            report(session, &error, "mir-body");
            return None;
        }
    };
    Some((output.value().value.clone(), dependency))
}

/// Hashes the HIR nodes that belong to one body, including their arena IDs.
///
/// Source text alone is not enough: the fingerprint must change when the body's
/// own nodes or their wiring change, even if the text around them does not. A
/// body owns its arenas, so this walks only that body's nodes and the cost is
/// linear in them. The spans it hashes make an edit that moves the body miss
/// too, which keeps replayed diagnostics on the current source generation.
pub(crate) fn body_structure(hir: &Hir, body: BodyId) -> Fingerprint {
    seal_macro_host::structure::body_structure(hir, body)
}

fn report(session: &Session, error: &QueryError, phase: &str) {
    session
        .diag()
        .bug(format!("the {phase} query failed: {error}"));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::SilentEmitter;
    use seal_hir::BodyKind;
    use seal_query::QueryKind;
    use seal_session::{Options, Session};
    use seal_span::FileName;

    use crate::frontend::{Lowered, ast_dependency, lex, lower_package, parse};

    use super::{BodyUnit, declarations, typeck_body};

    /// Only the `edited` body changes between the two generations, and it is the
    /// last body in the file so the edit does not move `stable`.
    const FIRST: &str = "func stable() -> i32 { 2 }\nfunc edited() -> i32 { 1 }\n";
    const SECOND: &str = "func stable() -> i32 { 2 }\nfunc edited() -> i32 { 1 + 1 }\n";

    /// Whether the file is new to the session or a new generation of one it
    /// already knows.
    #[derive(Clone, Copy)]
    enum Generation {
        First,
        Next,
    }

    fn lower(session: &Session, unit_key: &str, text: &str, generation: Generation) -> Lowered {
        let name = FileName::virtual_name("bodies.sl");
        let file_id = match generation {
            Generation::First => session.add_file(name, text.to_owned()),
            Generation::Next => session.add_file_distinct(name, text.to_owned()),
        }
        .expect("source");
        let file = session.source_map().file(file_id).expect("source file");
        let tokens = lex(session, file_id, &file).expect("lex");
        let ast = parse(session, file_id, &file, &tokens).expect("parse");
        let plan = seal_hir::PackagePlan::single(session.interner().intern("main"), file_id);
        let dependency = ast_dependency(session, file_id, &file).expect("parse dependency");
        lower_package(
            session,
            unit_key,
            &plan,
            &[(file_id, Arc::unwrap_or_clone(ast))],
            [dependency],
            &crate::timings::MacroTimings::disabled(),
        )
        .expect("hir")
    }

    /// Type-checks every non-closure user body of one HIR and returns how many ran.
    ///
    /// Compiler-owned builtin bodies are skipped: they are not part of the
    /// unit's source and stay cached independently.
    fn check_bodies(session: &Session, unit_key: &str, lowered: &Lowered) -> usize {
        let hir = lowered
            .hir
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let declarations = declarations(session, unit_key, &hir, lowered.dependency.clone())
            .expect("declarations");
        let unit = BodyUnit {
            session,
            unit_key,
            hir: &hir,
            hir_dependency: lowered.dependency.clone(),
            declarations: &declarations,
        };
        let query = seal_const_query::ConstQuery::new(
            &hir,
            session.diag(),
            session.interner(),
            session.target().pointer_width(),
            &declarations.results,
        );
        let mut checked = 0;
        for body in hir.bodies() {
            if body.kind == BodyKind::Closure || hir.is_builtin_def(body.owner) {
                continue;
            }
            typeck_body(&unit, body.id(), &query).expect("the body is type-checked");
            checked += 1;
        }
        checked
    }

    #[test]
    fn const_declaration_edits_invalidate_declarations_and_bodies() {
        let cases = [
            (
                "const initializer",
                "const LEN: usize = 2;\nfunc value() -> [u8; LEN] { [0; LEN] }\n",
                "const LEN: usize = 3;\nfunc value() -> [u8; LEN] { [0; LEN] }\n",
            ),
            (
                "anonymous const expression",
                "func value() -> [u8; { 1 + 1 }] { [0; { 1 + 1 }] }\n",
                "func value() -> [u8; { 2 + 1 }] { [0; { 2 + 1 }] }\n",
            ),
        ];
        for (name, before, after) in cases {
            let session =
                Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                    .expect("session");
            let unit_key = "incremental-const-bodies";
            let first = lower(&session, unit_key, before, Generation::First);
            check_bodies(&session, unit_key, &first);

            session.queries().reset_stats();
            let second = lower(&session, unit_key, after, Generation::Next);
            check_bodies(&session, unit_key, &second);

            let stats = session.queries().stats();
            let declarations = &stats.by_kind[&QueryKind::Signature];
            assert_eq!(
                declarations.misses, 1,
                "a {name} edit recomputes declarations: {stats:?}"
            );
            let typeck = &stats.by_kind[&QueryKind::TypeckBody];
            assert!(
                typeck.misses >= 1 && typeck.hits == 0,
                "a {name} edit invalidates dependent bodies: {stats:?}"
            );
            let hir = &stats.by_kind[&QueryKind::ModuleItems];
            assert_eq!(
                hir.backdated, 0,
                "the declaration fingerprint changes with a {name}: {stats:?}"
            );
        }
    }

    #[test]
    fn a_body_edit_type_checks_only_that_body() {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let unit_key = "incremental-bodies";

        let first = lower(&session, unit_key, FIRST, Generation::First);
        assert_eq!(check_bodies(&session, unit_key, &first), 2);

        session.queries().reset_stats();
        let second = lower(&session, unit_key, SECOND, Generation::Next);
        assert_eq!(check_bodies(&session, unit_key, &second), 2);

        let stats = session.queries().stats();
        let typeck = &stats.by_kind[&QueryKind::TypeckBody];
        assert_eq!(
            typeck.misses, 1,
            "only the edited body is type-checked again: {stats:?}"
        );
        assert_eq!(
            typeck.hits, 1,
            "the untouched body keeps its result: {stats:?}"
        );
        let hir = &stats.by_kind[&QueryKind::ModuleItems];
        assert_eq!(
            hir.backdated, 1,
            "the HIR is recomputed but its declaration fingerprint is unchanged: {stats:?}"
        );
        let declarations = &stats.by_kind[&QueryKind::Signature];
        assert_eq!(
            (declarations.misses, declarations.hits),
            (0, 1),
            "the declarations table is reused: {stats:?}"
        );
    }

    /// Source where the edit is above another body: the edited body grows and
    /// moves the next one.
    const MOVING_FIRST: &str = "func edited() -> i32 { 1 }\nfunc moved() -> i32 { 2 }\n";
    const MOVING_SECOND: &str = "func edited() -> i32 { 1 + 1 }\nfunc moved() -> i32 { 2 }\n";

    #[test]
    fn an_edit_that_moves_a_body_rechecks_it_too() {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let unit_key = "moving-bodies";

        let first = lower(&session, unit_key, MOVING_FIRST, Generation::First);
        assert_eq!(check_bodies(&session, unit_key, &first), 2);

        session.queries().reset_stats();
        let second = lower(&session, unit_key, MOVING_SECOND, Generation::Next);
        assert_eq!(check_bodies(&session, unit_key, &second), 2);

        let stats = session.queries().stats();
        let typeck = &stats.by_kind[&QueryKind::TypeckBody];
        assert_eq!(
            (typeck.misses, typeck.hits),
            (2, 0),
            "a body the edit moved is re-checked, so a replayed diagnostic keeps the current spans: {stats:?}"
        );
    }
}
