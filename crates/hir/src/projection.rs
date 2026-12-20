//! Bounds that an associated type promises.

use seal_ty::{Bound, TyId};

use crate::Hir;

/// Returns the bounds `projection` promises, instantiated for its use site.
///
/// A projection of a trait with no matching declaration, or one whose
/// declaration carries no bounds, promises nothing and returns an empty list.
pub fn projection_bounds(hir: &Hir, projection: TyId) -> Vec<Bound> {
    seal_ty::projection::projection_bounds(hir.ty_ctxt(), projection)
}
