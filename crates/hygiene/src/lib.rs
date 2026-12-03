//! Scope sets and the context algebra the resolver resolves with.
//!
//! A token's context is not an opaque number for its own sake: it is a set of
//! **scopes**. A scope is a definition site (one per macro definition, so
//! template names resolve beside the definition), an introduction scope (one
//! per expansion or `fresh()` call, so two expansions never collide), or the
//! call site (the caller's own names). A reference resolves to the binding whose
//! set is the largest subset of the reference's set, which is the rule that
//! makes splicing caller tokens into a template block compose without capture.
//!
//! The crate is pure: it owns the set algebra, the scope and context tables, and
//! the session guard. It does not parse, resolve, or emit diagnostics; a stale
//! context is returned as a typed error and the caller decides which diagnostic
//! to report.
//!
//! Determinism is part of the contract, not a test detail: every identifier is
//! allocated from a counter in call order, every set is a sorted sequence or a
//! bitset that iterates in ascending order, and no hash iteration ever reaches an
//! identifier or a diagnostic. Two clean runs that perform the same operations
//! produce the same identifiers.

#![warn(missing_docs)]

mod context;
mod error;
mod scope;
mod set;

#[cfg(test)]
mod tests;

pub use context::{ContextData, ContextId, ContextKind, Contexts, ROOT};
pub use error::StaleContext;
pub use scope::{DefSiteId, MarkId, ScopeData, ScopeId, ScopeKind};
pub use set::ScopeSet;

/// Identifies one compilation session of a [`Contexts`] table.
///
/// The table resets between compilations, and identifiers then start at zero
/// again, so the number alone cannot tell a fresh context from a stale one. The
/// session can: every context and scope records the session that allocated it,
/// and an operation on a context from another session is [`StaleContext`], never
/// a silent reuse of whatever now occupies the same index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SessionId(u32);

impl SessionId {
    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Creates a session from a raw value.
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}
