//! Running a cached phase against a private diagnostic context.
//!
//! The engine owns the facility: a phase writes into a context of its own, so a
//! run that ends up being reused does not report twice, and the caller replays
//! the diagnostics the cache stored with the value. This module is the driver's
//! side of that contract — it borrows the five facts from the session and hands
//! the engine its own view.

use seal_diagnostics::{DiagCtxt, Diagnostic};
use seal_session::Session;

pub(crate) use seal_expansion::query_cache::Cached;

/// Runs `compute` against a private diagnostic context.
pub(crate) fn with_diagnostics<T>(
    session: &Session,
    compute: impl FnOnce(&DiagCtxt) -> T,
) -> (T, Vec<Diagnostic>) {
    seal_expansion::query_cache::with_diagnostics(&crate::engine_context(session), compute)
}

/// Replays a cached phase's diagnostics into the session.
pub(crate) fn replay<T>(session: &Session, cached: &Cached<T>) {
    seal_expansion::query_cache::replay(&crate::engine_context(session), cached);
}
