//! Naming the lowering pass's syntax contexts for the cache.
//!
//! A stored token carries the context it was emitted with, and a context is a
//! handle into a table one process owns. The engine below the cache answers what
//! a context was interned from, so the cache can write the pair down and intern
//! it again in the next session. This adapter is the one place that turns those
//! two questions into the pass's operations, so the cache never reaches into a
//! hygiene table it does not own.

use seal_expansion::cache::{ContextKey, ContextSink, ContextSource};
use seal_hir::TypeQueries;
use seal_symbol::SyntaxContextId;

/// The cache's view of one lowering pass.
///
/// A pass answers both directions: it names a context it interned, and it
/// interns a context a previous build named. One adapter serves both, because a
/// lookup interns the entry's contexts and then the store names the contexts of
/// the result, one after the other on the same thread.
pub(crate) struct PassContexts<'a> {
    /// The pass that owns the hygiene table.
    pass: &'a mut dyn TypeQueries,
}

impl<'a> PassContexts<'a> {
    /// Builds the adapter over one pass.
    pub(crate) fn new(pass: &'a mut dyn TypeQueries) -> Self {
        Self { pass }
    }
}

impl ContextSource for PassContexts<'_> {
    fn key(&self, ctx: SyntaxContextId) -> Option<ContextKey> {
        self.pass.context_key(ctx)
    }
}

impl ContextSink for PassContexts<'_> {
    fn intern(&mut self, key: ContextKey) -> Option<SyntaxContextId> {
        self.pass.intern_context(key)
    }
}
