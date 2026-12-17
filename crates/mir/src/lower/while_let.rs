//! Lowering `while let` loops.
//!
//! The scrutinee is evaluated at the loop head on every iteration. The pattern
//! tests that value and jumps to the exit when it fails; a successful match
//! binds its names and runs the body, whose backedge returns to the head.
//! `continue` therefore reevaluates the scrutinee, and `break` leaves the loop.

use seal_hir::{HirBlockId, HirExprId, HirPatternId};
use seal_span::Span;

use super::BodyLowering;
use crate::id::BasicBlockId;

impl BodyLowering<'_> {
    /// Lowers one `while let` statement.
    pub(super) fn lower_while_let(
        &mut self,
        pattern: HirPatternId,
        scrutinee: HirExprId,
        body: HirBlockId,
        span: Span,
    ) {
        let condition = self.new_block();
        let exit = self.new_block();

        self.terminate_goto(condition, span);
        self.current = Some(condition);

        let ty = self.expr_ty(scrutinee);
        let subject = self.lower_scrutinee_place(scrutinee, span);
        let owned_subject = subject.owned;
        let subject_needs_drop =
            owned_subject.is_some_and(|local| self.owned_local_needs_drop(local));
        // Every iteration owns the scrutinee temporary and the pattern
        // bindings, so leaving the body from anywhere drops that iteration's
        // values. A failed pattern drops the temporary before the exit.
        let owned = self.declare_pattern_bindings(pattern);
        let cleanup = if subject_needs_drop {
            Some(self.new_block())
        } else {
            None
        };
        let failure_target = cleanup.unwrap_or(exit);

        let mut alternatives = self.expand_pattern(pattern);
        if alternatives.is_empty() {
            self.terminate_goto(failure_target, span);
        } else {
            let mut entry = self
                .current
                .expect("a while let loop follows a reachable scrutinee");
            let mut failures: Vec<BasicBlockId> =
                Vec::with_capacity(alternatives.len().saturating_sub(1));
            for _ in 0..alternatives.len().saturating_sub(1) {
                failures.push(self.new_block());
            }

            for (position, alternative) in alternatives.drain(..).enumerate() {
                let fail = failures.get(position).copied().unwrap_or(failure_target);
                let mut bindings = Vec::new();
                self.current = Some(entry);
                self.lower_flat_pattern(
                    &alternative,
                    subject.place.clone(),
                    ty,
                    fail,
                    &mut bindings,
                );
                self.bind_all(&bindings, span);

                let mut scope = Self::owned_scope_local(owned_subject);
                scope.extend(owned.iter().copied());
                let depth = self.scopes.len();
                self.loops.push(super::LoopTargets {
                    break_to: exit,
                    continue_to: condition,
                    depth,
                });
                self.lower_block_with(body, None, scope);
                self.loops.pop();
                if self.current.is_some() {
                    self.terminate_goto(condition, span);
                }
                entry = fail;
            }
        }

        if let Some(cleanup) = cleanup {
            self.current = Some(cleanup);
            if let Some(local) = owned_subject {
                self.drop_owned_local(local, span);
            }
            self.terminate_goto(exit, span);
        }

        self.current = Some(exit);
    }
}
