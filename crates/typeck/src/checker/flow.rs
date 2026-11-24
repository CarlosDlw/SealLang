//! Definite-initialization state over move paths.

use seal_def::DefId;
use seal_ty::{InitPaths, InitState, PathElem, TyCtxt, TyId};

/// Which move paths are definitely initialized at one program point, and
/// whether that point is unreachable.
#[derive(Clone, Debug)]
pub(crate) struct Flow {
    init: InitPaths<DefId>,
    pub(crate) diverges: bool,
}

impl Flow {
    pub(crate) fn new() -> Self {
        Self {
            init: InitPaths::new(),
            diverges: false,
        }
    }

    /// Returns the initialization state of a place.
    pub(crate) fn state(
        &self,
        local: DefId,
        path: &[PathElem],
        root_ty: TyId,
        tcx: &TyCtxt,
    ) -> InitState {
        self.init.state(local, path, tcx, root_ty)
    }

    /// Records that a place was assigned, covering its descendants.
    pub(crate) fn assign(&mut self, local: DefId, path: &[PathElem]) {
        self.init.assign(local, path);
    }

    /// Records that a place was moved out, so later uses are rejected.
    pub(crate) fn move_out(&mut self, local: DefId, path: &[PathElem]) {
        self.init.move_out(local, path);
    }

    /// Records that the union at `union_path` has `field` active.
    pub(crate) fn assign_union(&mut self, local: DefId, union_path: &[PathElem], field: DefId) {
        self.init.assign_union(local, union_path, field);
    }

    /// Returns the proven active field of a union place.
    pub(crate) fn union_active(&self, local: DefId, union_path: &[PathElem]) -> Option<DefId> {
        self.init.union_active(local, union_path)
    }

    /// Returns every proven union-active fact below `base_path`, relative to it.
    pub(crate) fn union_facts(
        &self,
        local: DefId,
        base_path: &[PathElem],
    ) -> Vec<(Vec<PathElem>, DefId)> {
        self.init.union_facts(local, base_path)
    }

    /// Records that every union at or below `path` lost its proven active
    /// field.
    pub(crate) fn invalidate_unions(&mut self, local: DefId, path: &[PathElem]) {
        self.init.invalidate_unions(local, path);
    }

    /// Drops every active-field fact that a loop body could have changed.
    ///
    /// A loop body is checked on a copy of the flow, so the exit state is the
    /// entry state. That is correct for initialization, but not for union
    /// facts: a body iteration can select another field. A fact survives only
    /// when the entry and the body agree on it; everything else becomes
    /// unknown, so later accesses need `unsafe`.
    pub(crate) fn keep_agreed_union_facts(&mut self, body: &Self) {
        let mut roots = self.init.union_roots();
        roots.extend(body.init.union_roots());
        for root in roots {
            if self.union_facts(root, &[]) != body.union_facts(root, &[]) {
                self.init.invalidate_unions(root, &[]);
            }
        }
    }

    /// Joins the states after the two arms of a conditional.
    ///
    /// A place is initialized afterwards only when both continuing paths
    /// initialize it. A path that diverged never reaches the join, so its state
    /// is ignored. When both paths diverge, the join is unreachable.
    pub(crate) fn merge(&mut self, then: Self, otherwise: Self) {
        if then.diverges && otherwise.diverges {
            self.diverges = true;
            self.init = then.init;
        } else if then.diverges {
            *self = otherwise;
        } else if otherwise.diverges {
            *self = then;
        } else {
            let mut init = then.init;
            init.join(&otherwise.init);
            self.init = init;
            self.diverges = false;
        }
    }
}
