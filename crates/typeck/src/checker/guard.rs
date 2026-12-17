//! Guard-scoped pattern binding access.
//!
//! A guard runs after the pattern tests succeed but before the arm commits.
//! It may read or share any binding because a failed guard leaves the scrutinee
//! untouched. It may not move, write, borrow exclusively, or consume a binding
//! because such an effect could not be undone when the guard fails.

use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::FxHashMap;
use seal_span::Span;
use seal_ty::TyId;

use super::{Checker, PlaceMode};
use crate::results::{BindingMode, PlaceRoot, ResolvedPlace};

/// One pattern binding visible to a guard.
#[derive(Clone)]
pub(crate) struct GuardBinding {
    /// The matched place the binding reads from, when the pattern matched a
    /// place. The guard lowers accesses directly through this place.
    pub(crate) source: Option<ResolvedPlace>,
    /// The matched value type, before a reference binding adds its pointer.
    pub(crate) ty: TyId,
    /// How the binding receives the matched value.
    pub(crate) mode: BindingMode,
}

/// Every pattern binding of the arm whose guard is being checked.
pub(crate) type GuardBindings = FxHashMap<DefId, GuardBinding>;

/// Why a guard operation is forbidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GuardViolation {
    /// Reading a non-`Copy` place by value would move it.
    Move,
    /// Writing through a pattern binding would mutate the scrutinee.
    Write,
    /// Taking an exclusive borrow would mutate the scrutinee.
    MutableBorrow,
    /// A receiver or argument would consume a binding by value.
    Consume,
}

impl Checker<'_> {
    /// Returns the guard context entry for `def`, when it names a pattern
    /// binding of the guard being checked.
    pub(super) fn guard_binding(&self, def: DefId) -> Option<&GuardBinding> {
        self.guard_bindings.as_ref()?.get(&def)
    }

    /// Returns the pattern binding that roots `place`, when it belongs to the
    /// guard being checked.
    pub(super) fn guard_binding_place(&self, place: Option<&ResolvedPlace>) -> Option<DefId> {
        let place = place?;
        let PlaceRoot::Local(def) = place.root else {
            return None;
        };
        self.guard_bindings
            .as_ref()
            .is_some_and(|bindings| bindings.contains_key(&def))
            .then_some(def)
    }

    /// Classifies a forbidden guard operation on a pattern binding place.
    pub(super) fn guard_place_violation(
        &self,
        place: Option<&ResolvedPlace>,
        ty: TyId,
        mode: PlaceMode,
    ) -> Option<GuardViolation> {
        if self.guard_bindings.is_none() || self.is_error(ty) {
            return None;
        }
        self.guard_binding_place(place)?;
        match mode {
            PlaceMode::Write => Some(GuardViolation::Write),
            PlaceMode::BorrowExclusive => Some(GuardViolation::MutableBorrow),
            PlaceMode::Read if !self.is_copy(ty) => Some(GuardViolation::Move),
            PlaceMode::Read | PlaceMode::Borrow => None,
        }
    }

    /// Reports a forbidden guard operation on `place` with `E2045`.
    pub(super) fn report_guard_violation(
        &mut self,
        span: Span,
        place: &ResolvedPlace,
        ty: TyId,
        violation: GuardViolation,
    ) {
        let text = self.place_text(place);
        match violation {
            GuardViolation::Move => {
                self.error(
                    codes::E2045,
                    span,
                    format!(
                        "the guard cannot move `{text}`, because `{}` is not `Copy`",
                        self.ty_text(ty)
                    ),
                )
                .help("move the check into the arm body, or borrow the binding instead")
                .emit();
            }
            GuardViolation::Write => {
                self.error(
                    codes::E2045,
                    span,
                    format!("the guard cannot write to `{text}`"),
                )
                .help("move the mutation into the arm body, or use a shared borrow in the guard")
                .emit();
            }
            GuardViolation::MutableBorrow => {
                self.error(
                    codes::E2045,
                    span,
                    format!("the guard cannot borrow `{text}` as mutable"),
                )
                .help("move the mutation into the arm body, or use a shared borrow in the guard")
                .emit();
            }
            GuardViolation::Consume => {
                self.error(
                    codes::E2045,
                    span,
                    format!("the guard cannot consume `{text}` by value"),
                )
                .help("move the check into the arm body, or call a method that borrows the binding")
                .emit();
            }
        }
    }

    /// Reports a guard operation that would consume a binding by value.
    pub(super) fn report_guard_consume(&mut self, span: Span, place: &ResolvedPlace) {
        let ty = place.ty;
        self.report_guard_violation(span, place, ty, GuardViolation::Consume);
    }
}
