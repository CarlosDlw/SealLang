//! Shared lowering of statement patterns and parameter prologues.
//!
//! A `let` pattern and a parameter pattern are both irrefutable at the source
//! level, but MIR still lowers their tests and binding assignments through the
//! same expansion as `match`. A failed test reaches either a dead block for a
//! context that cannot fail or the failure block of `let ... else`.
//!
//! Bindings are assigned only after every test of an alternative succeeds, and
//! a binding local joins its owning scope only after the failure path has been
//! lowered. That order keeps a failure path from dropping a local that was
//! never initialized.

use seal_def::DefId;
use seal_hir::{HirBlockId, HirExprId, HirPatternId, PatternKind};
use seal_span::Span;
use seal_ty::TyId;
use seal_typeck::BindingMode;

use super::super::BodyLowering;
use crate::body::{LocalDecl, LocalKind};
use crate::id::BasicBlockId;
use crate::place::Place;
use crate::terminator::TerminatorKind;

impl BodyLowering<'_> {
    /// Lowers a `let` statement with a pattern.
    pub(in crate::lower) fn lower_let_pattern(
        &mut self,
        pattern: HirPatternId,
        init: Option<HirExprId>,
        else_block: Option<HirBlockId>,
        span: Span,
    ) {
        if let Some(definition) = self.simple_let_binding(pattern, else_block) {
            self.lower_simple_let(definition, init, span);
            return;
        }

        let Some(init) = init else {
            let bindings = self.declare_pattern_bindings(pattern);
            for local in bindings {
                self.register_local(local);
            }
            return;
        };

        let pattern_span = self.body.pattern(pattern).span;
        let subject_ty = self.expr_ty(init);
        let subject = self.lower_let_scrutinee_place(init, span);
        if self.current.is_none() {
            // The initializer diverges: neither pattern testing nor `else`
            // runs.
            return;
        }

        let borrows_subject = self.pattern_borrows_subject(pattern);
        if borrows_subject && let Some(local) = subject.owned {
            self.promote_temp(local);
        }
        let bindings = self.declare_pattern_bindings(pattern);
        let success = self.new_block();

        if let Some(else_block) = else_block {
            let failure = self.new_block();
            self.lower_pattern_chain(
                pattern,
                subject.place.clone(),
                subject_ty,
                success,
                failure,
                pattern_span,
            );

            // The failure block owns the statement temps and the owned subject
            // temporary, and it runs before any binding local joins a scope.
            self.current = Some(failure);
            self.drop_statement_temps(span);
            if borrows_subject && let Some(local) = subject.owned {
                self.drop_owned_local(local, span);
            }
            self.lower_block(else_block, None);
            if self.current.is_some() {
                // Type checking requires a diverging `else`; ending any
                // recovered fallthrough keeps the MIR block terminated.
                self.terminate(TerminatorKind::Unreachable, span);
            }
            self.current = Some(success);
        } else {
            let failure = self.dead_block(span);
            self.lower_pattern_chain(
                pattern,
                subject.place.clone(),
                subject_ty,
                success,
                failure,
                pattern_span,
            );
            self.current = Some(success);
        }

        for local in bindings {
            self.register_local(local);
        }
    }

    /// Emits parameter pattern prologues after the ABI parameter locals are
    /// established and before the body block starts.
    pub(in crate::lower) fn lower_parameter_prologues(&mut self) {
        if !self.body.params.iter().any(|param| param.pattern.is_some()) {
            return;
        }
        // Pattern bindings drop after body locals and before the hidden
        // parameter locals, so they get their own scope on top of parameters.
        self.push_scope(Vec::new());
        for param in &self.body.params {
            let Some(pattern) = param.pattern else {
                continue;
            };
            let pattern_span = self.body.pattern(pattern).span;
            let Some(param_local) = self.local_of.get(&param.def).copied() else {
                continue;
            };
            let ty = self.locals[param_local].ty;
            let bindings = self.declare_pattern_bindings(pattern);
            let success = self.new_block();
            let failure = self.dead_block(pattern_span);
            self.lower_pattern_chain(
                pattern,
                Place::local(param_local),
                ty,
                success,
                failure,
                pattern_span,
            );
            self.current = Some(success);
            for local in bindings {
                self.register_local(local);
            }
        }
    }

    /// Returns the definition of a plain single binding that can take the
    /// existing direct-assignment path.
    fn simple_let_binding(
        &self,
        pattern: HirPatternId,
        else_block: Option<HirBlockId>,
    ) -> Option<DefId> {
        if else_block.is_some() {
            return None;
        }
        match &self.body.pattern(pattern).kind {
            PatternKind::Binding {
                def,
                by_ref: None,
                pattern: None,
                ..
            } => {
                if matches!(
                    self.typeck.binding_mode(*def),
                    Some(BindingMode::Value) | None
                ) {
                    Some(*def)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Lowers the existing plain `let name = value;` shape without an extra
    /// subject temporary.
    fn lower_simple_let(&mut self, definition: DefId, init: Option<HirExprId>, span: Span) {
        let ty = self.expr_or_local_ty(definition);
        let name = Some(self.hir.definitions().name(definition));
        let local = self.push_local(LocalDecl {
            ty,
            name,
            kind: LocalKind::Binding,
            span,
        });
        self.local_of.insert(definition, local);
        if let Some(init) = init {
            self.lower_expr_into(init, Some(Place::local(local)));
        }
        self.register_local(local);
    }

    /// Lowers one chain of pattern alternatives from the current open block.
    ///
    /// Each alternative jumps to `success` after assigning its bindings; a
    /// failed alternative tests the next one, and the last failure jumps to
    /// `fail`. The caller sets the current block after the chain is emitted.
    pub(in crate::lower) fn lower_pattern_chain(
        &mut self,
        pattern: HirPatternId,
        place: Place,
        ty: TyId,
        success: BasicBlockId,
        fail: BasicBlockId,
        span: Span,
    ) {
        let Some(entry) = self.current else {
            return;
        };
        let alternatives = self.expand_pattern(pattern);
        if alternatives.is_empty() {
            self.terminate_goto(fail, span);
            return;
        }
        let mut failures = Vec::with_capacity(alternatives.len().saturating_sub(1));
        for _ in 0..alternatives.len().saturating_sub(1) {
            failures.push(self.new_block());
        }

        let mut alternative_entry = entry;
        for (position, alternative) in alternatives.iter().enumerate() {
            let alternative_fail = failures.get(position).copied().unwrap_or(fail);
            self.current = Some(alternative_entry);
            let mut bindings = Vec::new();
            self.lower_flat_pattern(
                alternative,
                place.clone(),
                ty,
                alternative_fail,
                &mut bindings,
            );
            if self.current.is_some() {
                self.bind_all(&bindings, span);
                self.terminate_goto(success, span);
            }
            alternative_entry = alternative_fail;
        }
    }

    /// Creates a detached failure block ending in `Unreachable`.
    pub(in crate::lower) fn dead_block(&mut self, span: Span) -> BasicBlockId {
        let saved = self.current;
        let dead = self.new_block();
        self.current = Some(dead);
        self.terminate(TerminatorKind::Unreachable, span);
        self.current = saved;
        dead
    }

    /// Returns whether any binding in the pattern borrows its matched place.
    ///
    /// A value initializer behind a borrowing binding is promoted to the
    /// enclosing block so the borrowed storage outlives the binding, matching
    /// the existing temporary-lifetime rule for `let` initializers.
    fn pattern_borrows_subject(&self, pattern: HirPatternId) -> bool {
        let mut pending = vec![pattern];
        while let Some(pattern) = pending.pop() {
            match &self.body.pattern(pattern).kind {
                PatternKind::Binding { def, pattern, .. } => {
                    if matches!(self.typeck.binding_mode(*def), Some(BindingMode::Ref(_))) {
                        return true;
                    }
                    if let Some(pattern) = pattern {
                        pending.push(*pattern);
                    }
                }
                PatternKind::Reference { pattern, .. } => pending.push(*pattern),
                PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => {
                    pending.extend(fields.iter().map(|(_, field)| *field));
                }
                PatternKind::Tuple(elements) => pending.extend(elements.iter().copied()),
                PatternKind::Array { prefix, suffix, .. } => {
                    pending.extend(prefix.iter().copied());
                    pending.extend(suffix.iter().copied());
                }
                PatternKind::Or(alternatives) => pending.extend(alternatives.iter().copied()),
                PatternKind::Wildcard
                | PatternKind::Literal(_)
                | PatternKind::Range { .. }
                | PatternKind::Error => {}
            }
        }
        false
    }
}
