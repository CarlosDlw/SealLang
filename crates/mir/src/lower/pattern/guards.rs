//! Guard lowering and arm-level guard failure routing.

use seal_def::DefId;
use seal_hir::HirExprId;
use seal_span::Span;

use super::super::BodyLowering;
use crate::id::BasicBlockId;
use crate::place::Place;
use crate::terminator::{SwitchTarget, TerminatorKind};

impl BodyLowering<'_> {
    /// Lowers a guard and commits the arm's bindings on success.
    ///
    /// A guard failure jumps to `fail`, which is the next arm of the match.
    /// It is never the next alternative of the same arm: an overlapping
    /// alternative must not retry the guard, because the guard ran once for the
    /// arm that matched. Copy bindings are materialized before the guard; all
    /// other bindings are materialized in the success block, so a failed guard
    /// never moves the scrutinee.
    pub(in crate::lower) fn lower_guarded_arm(
        &mut self,
        bindings: &[(DefId, Place)],
        guard: HirExprId,
        fail: BasicBlockId,
        span: Span,
    ) {
        for (definition, place) in bindings {
            let ty = self.expr_or_local_ty(*definition);
            if self.hir.ty_ctxt().is_copy_with(ty, &self.param_env) {
                self.bind_one(*definition, place.clone(), span);
            }
        }

        let guard_operand = self.lower_operand(guard);
        let pass = self.new_block();
        self.terminate(
            TerminatorKind::SwitchInt {
                discriminant: guard_operand,
                targets: vec![SwitchTarget {
                    value: 1,
                    target: pass,
                }],
                otherwise: fail,
            },
            span,
        );
        self.current = Some(pass);
        for (definition, place) in bindings {
            let ty = self.expr_or_local_ty(*definition);
            if !self.hir.ty_ctxt().is_copy_with(ty, &self.param_env) {
                self.bind_one(*definition, place.clone(), span);
            }
        }
    }
}
