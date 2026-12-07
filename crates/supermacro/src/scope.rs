//! Context operations at the macro boundary.
//!
//! A macro body builds, joins, and strips syntax contexts through the kernel.
//! The compiler owns the hygiene table; this module is the checked interface a
//! body sees. Contexts travel as handles like every other boundary value, and
//! every operation is validated before the table is read.
//!
//! The trait is implemented by the driver, which owns the live hygiene table
//! through the lowering pass. A kernel built without one refuses every
//! operation instead of inventing a context.

use seal_expand::HygieneError;
use seal_symbol::SyntaxContextId;

/// The compiler operations a macro body can ask for.
///
/// `call_site` is the invocation's caller context, so a name built from it is
/// visible exactly where the call was written. `definition` and `fresh` are
/// built over the enclosing macro's definition site; `fresh` adds one new
/// introduction scope, so two calls never share a temporary.
pub trait ScopeOps {
    /// Returns the session the context table belongs to.
    ///
    /// A context handle from another session is stale; the kernel compares this
    /// value before every operation and reports `E2340` instead of resolving
    /// against whatever reused the index.
    fn session(&self) -> u32;

    /// Returns the caller's context.
    fn call_site(&mut self) -> SyntaxContextId;

    /// Returns the enclosing definition's context.
    fn definition(&mut self) -> Result<SyntaxContextId, HygieneError>;

    /// Returns a fresh context over the enclosing definition site.
    fn fresh(&mut self) -> Result<SyntaxContextId, HygieneError>;

    /// Joins two contexts of one definition-site family.
    fn join(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, HygieneError>;

    /// Removes the current invocation's scopes from `context`.
    fn strip(&mut self, context: SyntaxContextId) -> Result<SyntaxContextId, HygieneError>;

    /// Returns the scope indices of a context, ascending.
    fn scopes(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError>;

    /// Returns the definition-site handles of a context, in scope order.
    fn def_sites(&self, context: SyntaxContextId) -> Result<Vec<u32>, HygieneError>;
}
