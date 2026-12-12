//! The MIR of one file.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_index::IndexVec;

use crate::body::Body;
use crate::id::BodyId;
use crate::validate::{ValidationError, validate_body};

/// All lowered bodies of a file.
#[derive(Clone, Debug, Default)]
pub struct Mir {
    /// Bodies in HIR order.
    pub bodies: IndexVec<BodyId, Body>,
    by_owner: FxHashMap<DefId, BodyId>,
}

impl Mir {
    /// Creates an empty MIR table.
    ///
    /// Incremental callers build the table from independently lowered bodies;
    /// [`crate::lower`] is the whole-program convenience path.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one lowered body and returns its dense index.
    pub fn push_body(&mut self, body: Body) -> BodyId {
        let owner = body.owner;
        let id = self.bodies.push(body);
        self.by_owner.insert(owner, id);
        id
    }

    /// Returns all bodies, indexable by [`BodyId`].
    #[inline]
    pub fn bodies(&self) -> &IndexVec<BodyId, Body> {
        &self.bodies
    }

    /// Returns a body.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this tree.
    #[inline]
    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id]
    }

    /// Returns the body owned by `owner`, if it has one.
    pub fn body_of(&self, owner: DefId) -> Option<&Body> {
        self.by_owner.get(&owner).map(|id| &self.bodies[*id])
    }

    /// Checks the structural invariants of every body.
    pub fn validate(&self) -> Result<(), ValidationError> {
        for body in self.bodies.iter() {
            validate_body(body, None)?;
        }
        Ok(())
    }

    /// Checks the structural and type invariants of every body.
    pub fn validate_with(&self, hir: &seal_hir::Hir) -> Result<(), BodyValidationError> {
        for body in self.bodies.iter() {
            validate_body(body, Some(hir)).map_err(|error| BodyValidationError {
                owner: body.owner,
                error,
            })?;
        }
        Ok(())
    }
}

/// A validation failure together with the body that produced it.
///
/// The phase that lowered the body reports this as an internal error, and a
/// reader needs to know which body broke the invariant, not only which rule it
/// broke.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyValidationError {
    /// The owner of the body whose invariants the failure broke.
    pub owner: DefId,
    /// The invariant that failed.
    pub error: ValidationError,
}

impl std::fmt::Display for BodyValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the body of {:?} breaks a MIR invariant: {}",
            self.owner, self.error
        )
    }
}

impl std::error::Error for BodyValidationError {}
