//! Lowering `match` expressions.
//!
//! The scrutinee is evaluated once into a temporary. Each arm is then a chain of
//! tests over that temporary. An or-pattern is expanded into alternatives before
//! lowering, so every alternative has one concrete sequence of field places.
//! Pattern tests fail to the next alternative; guard failures skip the rest of
//! the arm and go to the next arm. Bindings are assigned only after the whole
//! pattern matched: assigning a non-`Copy` field earlier would move it out of
//! the scrutinee even when a later test failed and a later arm needed the value.
//!
//! A guard runs once after its arm's pattern matched as a whole. Copy bindings
//! are assigned before the guard; type checking rejects a guard that reads any
//! other binding.

use seal_hir::MatchArm;
use seal_span::Span;

use super::BodyLowering;
use crate::id::BasicBlockId;
use crate::place::Place;
use crate::terminator::TerminatorKind;

impl BodyLowering<'_> {
    /// Lowers one `match` expression.
    pub(super) fn lower_match(
        &mut self,
        scrutinee: seal_hir::HirExprId,
        arms: &[MatchArm],
        dest: Option<Place>,
        span: Span,
    ) {
        let ty = self.expr_ty(scrutinee);
        let subject = self.new_temp(ty, span);
        self.lower_expr_into(scrutinee, Some(subject.clone()));

        if arms.is_empty() {
            // The scrutinee is evaluated once, then a zero-arm match diverges:
            // type checking only accepts it for an uninhabited type. Ending the
            // current block with `Unreachable` avoids an unterminated join block.
            if self.current.is_some() {
                self.terminate(TerminatorKind::Unreachable, span);
            }
            return;
        }

        let start = self
            .current
            .expect("a match expression follows a reachable scrutinee");
        let join = self.new_block();
        let dead = self.new_block();
        let saved = self.current;
        self.current = Some(dead);
        self.terminate(TerminatorKind::Unreachable, span);
        self.current = saved;

        let mut entry = start;
        for (index, arm) in arms.iter().enumerate() {
            let last = index + 1 == arms.len();
            let next_arm = if last { dead } else { self.new_block() };
            let owned = self.declare_pattern_bindings(arm.pattern);

            let alternatives = self.expand_pattern(arm.pattern);
            if alternatives.is_empty() {
                self.current = Some(entry);
                self.terminate_goto(next_arm, span);
                entry = next_arm;
                continue;
            }
            let mut fails = Vec::with_capacity(alternatives.len().saturating_sub(1));
            for _ in 0..alternatives.len().saturating_sub(1) {
                fails.push(self.new_block());
            }

            let mut alternative_entry = entry;
            for (position, alternative) in alternatives.into_iter().enumerate() {
                let pattern_fail = fails.get(position).copied().unwrap_or(next_arm);
                let mut bindings = Vec::new();
                self.current = Some(alternative_entry);
                // The bindings live as long as the arm: they are dropped when it
                // ends, after the locals its body declared.
                self.push_scope(owned.clone());
                self.lower_flat_pattern(
                    &alternative,
                    subject.clone(),
                    ty,
                    pattern_fail,
                    &mut bindings,
                );

                if let Some(guard) = arm.guard {
                    // A failed guard skips every remaining alternative of this
                    // arm and continues with the next arm.
                    self.lower_guarded_arm(&bindings, guard, next_arm, arm.span);
                } else {
                    self.bind_all(&bindings, arm.span);
                }
                self.lower_arm_body(arm.body, dest.clone(), join, arm.span);
                self.pop_scope(arm.span);

                alternative_entry = pattern_fail;
            }

            self.current = Some(next_arm);
            entry = next_arm;
        }

        self.current = Some(join);
    }

    /// Lowers one arm body and routes it to the join block.
    fn lower_arm_body(
        &mut self,
        body: seal_hir::HirExprId,
        dest: Option<Place>,
        join: BasicBlockId,
        span: Span,
    ) {
        self.lower_expr_into(body, dest);
        if self.current.is_some() {
            self.terminate_goto(join, span);
        }
    }
}
