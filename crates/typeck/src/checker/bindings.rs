//! Binding-position pattern rules: `let`, parameters, and closure parameters.
//!
//! These positions reuse the match pattern engine but impose one extra rule:
//! except for `let ... else`, the pattern must be irrefutable. Parameter
//! patterns are always irrefutable because there is no failure block to run.
//! The hidden synthetic parameter is matched as a local place, so moves and
//! fine-grained partial moves behave exactly as in a `let` statement.

use seal_def::DefId;
use seal_error_codes as codes;
use seal_hir::{HirPatternId, ParamData, PatternKind};
use seal_ty::TyId;

use super::Checker;
use super::exhaustive::PatternIrrefutability;
use super::flow::Flow;
use crate::results::{BindingMode, PlaceRoot, ResolvedPlace};

impl Checker<'_> {
    /// Builds the place of a declared local with no projections.
    pub(super) fn local_place(&self, def: DefId, ty: TyId) -> ResolvedPlace {
        ResolvedPlace {
            root: PlaceRoot::Local(def),
            root_ty: ty,
            projections: Vec::new(),
            ty,
            deref: None,
            raw_deref: None,
            exclusive_deref: true,
        }
    }

    /// Returns a usable expected type for a pattern matched against `!`.
    ///
    /// An initializer that diverges never reaches the pattern test. The
    /// pattern still determines its bindings, so aggregate patterns derive
    /// their own aggregate type instead of reporting a mismatch against `!`.
    pub(super) fn pattern_expected_for_never(&mut self, pattern: HirPatternId) -> TyId {
        match self.body().pattern(pattern).kind.clone() {
            PatternKind::Variant { adt, .. } | PatternKind::Struct { adt, .. } => {
                match self.hir.adt(adt) {
                    Some(adt) => self.pattern_adt_ty(adt),
                    None => self.error_ty(),
                }
            }
            PatternKind::Tuple(elements) => {
                let element_tys: Vec<TyId> = elements
                    .iter()
                    .map(|_| self.infer.fresh_ty_var(self.hir.ty_ctxt()))
                    .collect();
                self.hir.ty_ctxt().tuple_ty(&element_tys)
            }
            PatternKind::Binding { .. } | PatternKind::Wildcard => self.never(),
            _ => self.error_ty(),
        }
    }

    /// Returns the definition when `pattern` is one plain by-value binding.
    ///
    /// Mutability is allowed. Explicit `ref`/`ref mut`, `@` subpatterns,
    /// wildcards, and structural patterns are not single bindings.
    pub(super) fn single_binding(&self, pattern: HirPatternId) -> Option<DefId> {
        match &self.body().pattern(pattern).kind {
            PatternKind::Binding {
                def,
                by_ref: None,
                pattern: None,
                ..
            } => Some(*def),
            _ => None,
        }
    }

    /// Checks one structural parameter pattern against its declared type.
    ///
    /// The hidden parameter local is already recorded and assigned. Its
    /// bindings become ordinary locals, moves out of the parameter update the
    /// flow, and a refutable pattern reports `E3162` or `E3163`.
    pub(super) fn check_parameter_pattern(
        &mut self,
        param: &ParamData,
        ty: TyId,
        flow: &mut Flow,
        closure: bool,
    ) {
        let Some(pattern) = param.pattern else {
            return;
        };
        let place = self.local_place(param.def, ty);
        let moves = self.check_pattern(pattern, ty, flow, Some(&place));
        self.apply_pattern_moves(flow, &moves);
        let span = self.body().pattern(pattern).span;
        let PatternIrrefutability::Refutable(witness) = self.pattern_irrefutability(pattern, ty)
        else {
            return;
        };
        let ty_text = self.ty_text(ty);
        let position = if closure {
            "closure parameter"
        } else {
            "parameter"
        };
        let message = match witness {
            Some(witness) => {
                format!("refutable pattern in {position} of type `{ty_text}`: {witness}")
            }
            None => format!("refutable pattern in {position} of type `{ty_text}`"),
        };
        let (code, help) = if closure {
            (
                codes::E3163,
                "use an irrefutable pattern, or accept the whole value and match it inside the closure body",
            )
        } else {
            (
                codes::E3162,
                "use an irrefutable pattern, or accept the whole value and match it inside the body",
            )
        };
        self.error(code, span, message).help(help).emit();
    }

    /// Records the binding mode of a plain initializerless `let` binding.
    pub(super) fn record_plain_binding(&mut self, def: DefId, ty: TyId) {
        self.results.record_local(def, ty);
        self.results.record_binding_mode(def, BindingMode::Value);
    }
}
