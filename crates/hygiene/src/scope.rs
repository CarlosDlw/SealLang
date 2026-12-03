//! Scopes: what a set is a set of.

use crate::SessionId;
use crate::context::ContextId;
use crate::set::ScopeSet;

/// Identifies one scope in a [`Contexts`](crate::Contexts) table.
///
/// The value carries the session that allocated it in its high half, so a scope
/// from a finished session can never collide with a fresh one, even though the
/// dense table index restarts at zero. Identifiers are allocated from a counter,
/// so allocation order is call order and never a hash order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeId(u64);

impl ScopeId {
    /// The root scope of the first session.
    pub const ROOT: Self = Self(0);

    /// Returns the dense table index within the session.
    pub const fn index(self) -> usize {
        (self.0 & 0xffff_ffff) as usize
    }

    /// Returns the session that allocated the scope.
    pub const fn session(self) -> SessionId {
        SessionId::from_u32((self.0 >> 32) as u32)
    }

    /// Creates a scope identifier for a session and a table index.
    pub(crate) const fn new(session: SessionId, index: usize) -> Self {
        Self(((session.as_u32() as u64) << 32) | (index as u64 & 0xffff_ffff))
    }

    /// Creates a scope identifier in the first session from a table index.
    ///
    /// # Panics
    ///
    /// Panics if `index` does not fit in 32 bits. The table refuses to allocate
    /// that many scopes, so reaching this panic is an internal invariant
    /// violation, not a runtime condition.
    pub fn from_index(index: usize) -> Self {
        match u32::try_from(index) {
            Ok(value) => Self::new(SessionId::default(), value as usize),
            Err(_) => panic!("scope index {index} exceeds the 32-bit scope space"),
        }
    }

    /// Returns the raw value.
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Returns the low half, for reports that print a table index.
    pub const fn as_u32(self) -> u32 {
        (self.0 & 0xffff_ffff) as u32
    }
}

/// Identifies one definition site.
///
/// The field is opaque: the caller maps its own module/file identity into a
/// number and never expects this crate to interpret it. Two definitions with the
/// same number are the same definition site; that is the whole contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DefSiteId(u32);

impl DefSiteId {
    /// The root definition site: source code, or a macro written in the file
    /// being compiled.
    pub const ROOT: Self = Self(0);

    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Creates a definition site from a raw value.
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}

/// The mark of one expansion.
///
/// Marks are allocated in expansion order. Mark zero is source code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MarkId(u32);

impl MarkId {
    /// The mark of source code.
    pub const ROOT: Self = Self(0);

    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Creates a mark from a raw value.
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}

/// What one scope means.
///
/// Only [`ScopeKind::Definition`], [`ScopeKind::Expansion`], and
/// [`ScopeKind::CallSite`] are members of a set. A join and a strip allocate a
/// scope to record the operation, so a trace can name it, but those scopes are
/// never inserted into a set: a binding cannot carry "this context was joined".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    /// The root scope. It is allocated once per session and is never a member.
    Root,
    /// One macro definition. Template names carry this scope, so they resolve
    /// beside the definition.
    Definition(DefSiteId),
    /// One expansion or `fresh()` call. Two expansions get different scopes, so
    /// their private names never collide.
    Expansion(MarkId),
    /// The caller's own names, spliced on request.
    CallSite,
    /// The record of a join of two contexts.
    Join(ContextId, ContextId),
    /// The record of a strip that removed these scopes from a context.
    Strip(ContextId, ScopeSet),
}

impl ScopeKind {
    /// Returns whether the scope may be a member of a [`ScopeSet`].
    pub const fn is_member(&self) -> bool {
        matches!(
            self,
            ScopeKind::Definition(_) | ScopeKind::Expansion(_) | ScopeKind::CallSite
        )
    }
}

/// One scope in the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeData {
    /// What the scope means.
    pub kind: ScopeKind,
    /// The session that allocated it.
    pub session: SessionId,
}
