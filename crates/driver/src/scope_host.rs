//! Answering a macro's context operations from the driver.
//!
//! The hygiene table lives inside the lowering pass; a macro body sees contexts
//! as handles. This adapter is the one place that turns a boundary question into
//! the pass's operation, so a fresh context, a join, and a strip all use the
//! same table the resolver reads after the expansion.
//!
//! The caller's context and the invocation's own context are fixed for the run:
//! `call_site` is the context captured tokens already carry, and `definition`,
//! `fresh`, and `strip` are built over the invocation's definition site. A macro
//! cannot choose another site, which is what keeps the operations from being a
//! way to relabel a name into a foreign module.

use std::cell::RefCell;
use std::rc::Rc;

use seal_expand::HygieneError;
use seal_hir::{ContextError, TypeQueries};
use seal_supermacro::ScopeOps;
use seal_symbol::SyntaxContextId;

/// The context operations of one invocation.
pub(crate) struct ScopeHost<'a> {
    /// The live pass, shared with the enclosing invocation.
    pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
    /// The context captured tokens carry: where the call was written.
    caller_ctx: SyntaxContextId,
    /// The context this invocation's own tokens carry.
    invocation_ctx: SyntaxContextId,
}

impl<'a> ScopeHost<'a> {
    /// Builds the provider for one invocation.
    pub(crate) fn new(
        pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
        caller_ctx: SyntaxContextId,
        invocation_ctx: SyntaxContextId,
    ) -> Self {
        Self {
            pass,
            caller_ctx,
            invocation_ctx,
        }
    }

    /// Runs one pass operation and maps its refusal to the boundary error.
    fn map<T>(result: Result<T, ContextError>) -> Result<T, HygieneError> {
        result.map_err(|error| match error {
            ContextError::Stale => HygieneError::Stale,
            ContextError::Foreign => HygieneError::Foreign,
        })
    }
}

impl ScopeOps for ScopeHost<'_> {
    fn session(&self) -> u32 {
        self.pass.borrow().context_session()
    }

    fn call_site(&mut self) -> SyntaxContextId {
        self.caller_ctx
    }

    fn definition(&mut self) -> Result<SyntaxContextId, HygieneError> {
        let ctx = self.invocation_ctx;
        Self::map(self.pass.borrow_mut().context_definition(ctx))
    }

    fn fresh(&mut self) -> Result<SyntaxContextId, HygieneError> {
        let ctx = self.invocation_ctx;
        Self::map(self.pass.borrow_mut().context_fresh(ctx))
    }

    fn join(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, HygieneError> {
        Self::map(self.pass.borrow_mut().context_join(left, right))
    }

    fn strip(&mut self, context: SyntaxContextId) -> Result<SyntaxContextId, HygieneError> {
        let owned = self.invocation_ctx;
        Self::map(self.pass.borrow_mut().context_strip(owned, context))
    }

    fn scopes(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError> {
        Self::map(self.pass.borrow().context_scopes(context))
    }

    fn def_sites(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError> {
        Self::map(self.pass.borrow().context_def_sites(context))
    }
}
