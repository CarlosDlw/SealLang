//! Errors raised by the context table.

use crate::SessionId;

/// A context or scope belongs to a previous session.
///
/// The table resets between compilations and identifiers restart at zero, so a
/// handle from a finished session would otherwise name whatever now occupies the
/// same index. The session guard turns that silent reuse into a typed error; HIR
/// converts it to `E2340` when the caller supplies a stale handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaleContext {
    /// The identifier the caller passed.
    pub id: u32,
    /// The session that allocated the identifier.
    pub found: SessionId,
    /// The session the table is in now.
    pub current: SessionId,
}

impl std::fmt::Display for StaleContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "handle {} belongs to session {} but the table is in session {}",
            self.id,
            self.found.as_u32(),
            self.current.as_u32()
        )
    }
}

impl std::error::Error for StaleContext {}
