//! The structural fingerprint of one HIR body.
//!
//! A body is the input of two decisions: whether a definition's unit is the same
//! unit as before, and whether a cached body may be reused across builds. Both
//! compare fingerprints, and both must be stable under a recomputation and
//! sensitive to an edit that reaches the body.

use seal_hash::{Fingerprint, StableHasher};
use seal_hir::{BodyId, Hir};

/// Hashes the HIR nodes that belong to one body, including their arena IDs.
///
/// Source text alone is not enough: the fingerprint must change when the body's
/// own nodes or their wiring change, even if the text around them does not. A
/// body owns its arenas, so this walks only that body's nodes and the cost is
/// linear in them. The spans it hashes make an edit that moves the body miss
/// too, which keeps replayed diagnostics on the current source generation.
pub fn body_structure(hir: &Hir, body: BodyId) -> Fingerprint {
    body_hir_fingerprint(hir, body)
}

fn body_hir_fingerprint(hir: &Hir, body: BodyId) -> Fingerprint {
    let body_data = &hir.bodies()[body];
    // Spans are file-local, so an unchanged body in a new source generation
    // renders identically when it did not move: `Span`'s debug form leaves the
    // file id out. A changed node, or a body the edit moved, still misses.
    let mut hasher = StableHasher::new();
    hasher.write_u32(body.index());
    hasher.write_u32(body_data.owner.index());
    hasher.write_str(&format!("{:?}", body_data.kind));
    hasher.write_u32(body_data.root.index());
    // Every node a body owns lives in its own arenas, so no span filter is
    // needed: an index or a node that changes in another body cannot reach
    // this body's fingerprint.
    for (index, expression) in body_data.exprs().iter_enumerated() {
        hasher.write_u32(index.index());
        hasher.write_str(&format!("{expression:?}"));
    }
    for (index, block) in body_data.blocks().iter_enumerated() {
        hasher.write_u32(index.index());
        hasher.write_str(&format!("{block:?}"));
    }
    for (index, pattern) in body_data.patterns().iter_enumerated() {
        hasher.write_u32(index.index());
        hasher.write_str(&format!("{pattern:?}"));
    }
    for (index, statement) in body_data.stmts().iter_enumerated() {
        hasher.write_u32(index.index());
        hasher.write_str(&format!("{statement:?}"));
    }
    hasher.finish()
}
