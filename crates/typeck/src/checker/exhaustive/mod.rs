//! Exhaustiveness and reachability of `match` arms.
//!
//! The algorithm is the classic usefulness check: an arm is reachable when its
//! pattern can match a value that no earlier unguarded pattern matches. The same
//! machinery, asked about a wildcard, produces a witness for a non-exhaustive
//! match. Guards never contribute coverage, because a guard can fail.
//!
//! This module is split into scalar domains, cover construction, and the
//! usefulness matrix so each layer has one responsibility. Or-patterns stay
//! structured in covers and are split lazily only when a constructor is
//! specialized.

mod cover;
pub(crate) mod domains;
mod usefulness;

use seal_error_codes as codes;
use seal_hir::{HirPatternId, MatchArm};
use seal_span::Span;
use seal_ty::TyId;

pub(crate) use cover::Cover;

use super::Checker;
use cover::cover_has_error;
use usefulness::{is_useful, witness};

impl Checker<'_> {
    /// Reports unreachable arms and a non-exhaustive match. Returns `true` when
    /// every value of `scrutinee_ty` is covered by an unguarded arm.
    pub(super) fn check_match_coverage(
        &self,
        scrutinee_ty: TyId,
        arms: &[MatchArm],
        span: Span,
    ) -> bool {
        let tcx = self.hir.ty_ctxt();
        let mut covered: Vec<Vec<Cover>> = Vec::new();

        for arm in arms {
            seal_cancel::checkpoint();
            let cover = self.cover_pattern(arm.pattern, scrutinee_ty);
            if cover_has_error(&cover) {
                // Type checking already reported the error. Skipping the arm
                // avoids cascading reachability diagnostics and never widens
                // its coverage.
                continue;
            }
            let reachable = is_useful(
                &covered,
                std::slice::from_ref(&cover),
                &[scrutinee_ty],
                tcx,
                self.pointer_width,
            );
            if !reachable {
                self.error(codes::E3033, arm.span, "this match arm is unreachable")
                    .help("remove the arm, or move it before the arm that covers it")
                    .emit();
            }
            if arm.guard.is_none() {
                covered.push(vec![cover]);
            }
        }

        let Some(witness) = witness(&covered, &[scrutinee_ty], tcx, self.pointer_width) else {
            return true;
        };
        let Some(missing) = witness.first() else {
            return false;
        };
        let message = if self.slice_reference_element(scrutinee_ty).is_some() {
            format!(
                "non-exhaustive match: the slice {} is not covered",
                self.slice_witness_text(missing)
            )
        } else {
            format!(
                "non-exhaustive match: the value `{}` is not covered",
                self.cover_text(missing)
            )
        };
        self.error(codes::E3032, span, message)
            .help("add an arm for it, or finish with `_ => ...`")
            .emit();
        false
    }

    /// Returns whether `pattern` matches every value of `ty`.
    ///
    /// A `for` loop repeats its body only when the element matches, so its
    /// pattern must be irrefutable; proving that is the same usefulness
    /// question as match exhaustiveness with one arm.
    pub(super) fn for_pattern_is_irrefutable(&self, pattern: HirPatternId, ty: TyId) -> bool {
        let cover = self.cover_pattern(pattern, ty);
        if cover_has_error(&cover) {
            // The pattern already produced a type diagnostic.
            return true;
        }
        let matrix = vec![vec![cover]];
        witness(&matrix, &[ty], self.hir.ty_ctxt(), self.pointer_width).is_none()
    }
}
