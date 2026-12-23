//! Conservative retained-memory estimates for query values.
//!
//! The query database only evicts values with a non-zero weight. Large
//! compiler artefacts (token streams, ASTs, HIR packages, declarations, typed
//! bodies, MIR bodies, and monomorphized bodies) declare an estimate here so a
//! persistent session's retained budget actually covers them. The numbers are
//! policy estimates, not allocator measurements: they approximate the dominant
//! heap cost from node counts and source sizes, and are deliberately generous
//! enough to evict old state before the process approaches the budget.
//!
//! Eviction is always safe: every query is pure, so a later request recomputes
//! the same value and the same fingerprint.

use seal_hir::{Body, BodyId, Hir};
use seal_lexer::{Lexed, Token, Trivia};
use seal_mir::Body as MirBody;
use seal_mono::SpecializedBody;

/// Estimated bytes for one lexed token stream.
pub(crate) fn lexed_bytes(lexed: &Lexed) -> u64 {
    let tokens = lexed.tokens.len() as u64 * std::mem::size_of::<Token>() as u64;
    let trivia = lexed.trivia.len() as u64 * std::mem::size_of::<Trivia>() as u64;
    (tokens.saturating_add(trivia)).saturating_add(std::mem::size_of::<Lexed>() as u64)
}

/// Estimated bytes for one parsed syntax tree.
pub(crate) fn ast_bytes(source_bytes: usize) -> u64 {
    (source_bytes as u64)
        .saturating_mul(16)
        .saturating_add(1024)
}

/// Estimated bytes for one lowered HIR package.
///
/// The estimate walks the definitions and bodies; the type arena is retained
/// separately by the session and is covered by the entry-count rule.
pub(crate) fn hir_bytes(hir: &Hir) -> u64 {
    let defs = hir.definitions().len() as u64 * 512;
    let bodies: u64 = hir.bodies().iter().map(hir_body_bytes).sum();
    defs.saturating_add(bodies).saturating_add(4096)
}

/// Estimated bytes for one HIR body.
pub(crate) fn hir_body_bytes(body: &Body) -> u64 {
    let params = body.params.len() as u64 * 64;
    let blocks = body.blocks().len() as u64 * 128;
    let patterns = body.patterns().len() as u64 * 128;
    let stmts = body.stmts().len() as u64 * 128;
    let exprs = body.exprs().len() as u64 * 256;
    params
        .saturating_add(blocks)
        .saturating_add(patterns)
        .saturating_add(stmts)
        .saturating_add(exprs)
        .saturating_add(512)
}

/// Estimated bytes for the shared declarations table of one HIR unit.
///
/// Declarations hold signatures and initializer results for the unit, so they
/// scale with definitions; this is a fraction of the HIR estimate plus a floor.
pub(crate) fn declarations_bytes(hir: &Hir) -> u64 {
    (hir.definitions().len() as u64)
        .saturating_mul(1024)
        .saturating_add(64 * 1024)
}

/// Estimated bytes for one type-checked body result.
pub(crate) fn typeck_body_bytes(hir: &Hir, body: BodyId) -> u64 {
    hir.bodies()
        .get(body)
        .map_or(0, |body| hir_body_bytes(body).saturating_mul(2))
        .max(512)
}

/// Estimated bytes for one lowered MIR body.
pub(crate) fn mir_body_bytes(hir: &Hir, body: BodyId) -> u64 {
    hir.bodies()
        .get(body)
        .map_or(0, |body| hir_body_bytes(body).saturating_mul(2))
        .max(512)
}

/// Estimated bytes for one monomorphized body.
pub(crate) fn specialized_body_bytes(sql: &SpecializedBody) -> u64 {
    mir_bytes(&sql.body).saturating_add(sql.events.len() as u64 * 64)
}

fn mir_bytes(body: &MirBody) -> u64 {
    let locals = body.locals.len() as u64 * 128;
    let blocks = body.blocks.len() as u64 * 256;
    locals.saturating_add(blocks).saturating_add(512)
}
