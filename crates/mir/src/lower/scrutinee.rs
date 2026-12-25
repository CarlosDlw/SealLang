//! Shared lowering of `match`, `if let`, and `while let` scrutinizes.
//!
//! A scrutinee that denotes a place is matched in place, so a non-moving
//! pattern leaves the source untouched and a binding moves only the path it
//! binds. A value expression has no place, so it is materialized once in a
//! temporary owned by the construct that consumes it.

use seal_hir::{ExprKind, HirExprId};
use seal_span::Span;

use super::BodyLowering;
use crate::id::LocalId;
use crate::place::Place;
use crate::statement::{DropKind, Statement};

/// The place a pattern matches and the optional temporary that owns it.
pub(in crate::lower) struct ScrutineeSubject {
    /// The source place the pattern tests and moves from.
    pub place: Place,
    /// The temporary holding a value expression, when one was created.
    pub owned: Option<LocalId>,
}

impl BodyLowering<'_> {
    /// Lowers a scrutinee exactly once and returns the source place.
    ///
    /// Direct place expressions keep their place and lower each index or
    /// operand subexpression once. A value expression is stored in a temporary
    /// that the caller owns through its construct scope; it is detached from
    /// the enclosing statement so that scope, not the statement, decides when
    /// the remaining value drops.
    pub(in crate::lower) fn lower_scrutinee_place(
        &mut self,
        expr: HirExprId,
        span: Span,
    ) -> ScrutineeSubject {
        self.lower_scrutinee_place_with_owner(expr, span, true)
    }

    /// Lowers a `let` initializer, keeping a value temporary owned by the
    /// statement so its drop runs at statement end unless a successful binding
    /// promotes it to the enclosing scope.
    pub(in crate::lower) fn lower_let_scrutinee_place(
        &mut self,
        expr: HirExprId,
        span: Span,
    ) -> ScrutineeSubject {
        self.lower_scrutinee_place_with_owner(expr, span, false)
    }

    fn lower_scrutinee_place_with_owner(
        &mut self,
        expr: HirExprId,
        span: Span,
        detach: bool,
    ) -> ScrutineeSubject {
        if let Some(place) = self.typeck.place(expr).cloned() {
            return ScrutineeSubject {
                place: self.resolved_place(&place),
                owned: None,
            };
        }
        if matches!(self.body.expr(expr).kind, ExprKind::Deref { .. }) {
            return ScrutineeSubject {
                place: self.place_of_expr(expr),
                owned: None,
            };
        }
        let ty = self.expr_ty(expr);
        let temporary = self.new_temp(ty, span);
        let owned = temporary.local_id();
        if detach && let Some(local) = owned {
            self.hand_over_temp(local);
        }
        self.lower_expr_into(expr, Some(temporary.clone()));
        ScrutineeSubject {
            place: temporary,
            owned,
        }
    }

    /// Returns the owning temporary local as a one-element scope list.
    pub(in crate::lower) fn owned_scope_local(owned: Option<LocalId>) -> Vec<LocalId> {
        owned.into_iter().collect()
    }

    /// Emits a scope drop for `local` when its type needs a destructor.
    pub(in crate::lower) fn drop_owned_local(&mut self, local: LocalId, span: Span) {
        if self.hir.ty_ctxt().needs_drop(self.locals[local].ty) {
            self.push_statement(Statement::drop(Place::local(local), DropKind::Scope, span));
        }
    }

    /// Returns whether `local` has a destructor to run.
    pub(in crate::lower) fn owned_local_needs_drop(&self, local: LocalId) -> bool {
        self.hir.ty_ctxt().needs_drop(self.locals[local].ty)
    }
}
