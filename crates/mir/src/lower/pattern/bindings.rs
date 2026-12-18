//! Binding locals for patterns and `for` loop pattern lowering.

use seal_def::DefId;
use seal_hir::{HirPatternId, PatternKind};
use seal_span::Span;

use super::super::BodyLowering;
use crate::body::{LocalDecl, LocalKind};
use crate::id::{BasicBlockId, LocalId};
use crate::place::Place;
use crate::rvalue::Rvalue;

impl BodyLowering<'_> {
    /// Emits binding assignments for an unguarded arm.
    pub(in crate::lower) fn bind_all(&mut self, bindings: &[(DefId, Place)], span: Span) {
        for (definition, place) in bindings {
            self.bind_one(*definition, place.clone(), span);
        }
    }

    /// Stores one binding's matched place into its local.
    ///
    /// `lower_guarded_arm` also calls this after the guard succeeds, so the
    /// helper is visible to the pattern module.
    pub(super) fn bind_one(&mut self, definition: DefId, place: Place, span: Span) {
        let ty = self.expr_or_local_ty(definition);
        let local = *self
            .local_of
            .get(&definition)
            .expect("every pattern binding received a MIR local");
        let mode = self
            .typeck
            .binding_mode(definition)
            .unwrap_or(seal_typeck::BindingMode::Value);
        match mode {
            seal_typeck::BindingMode::Value => {
                let operand = self.place_operand(place, ty);
                self.assign_operand(Place::local(local), operand, span);
            }
            seal_typeck::BindingMode::Ref(kind) => {
                self.assign_rvalue(Place::local(local), Rvalue::Ref { place, kind }, span);
            }
        }
    }

    /// Declares a MIR local per pattern binding and returns them in order.
    ///
    /// The caller hands the returned locals to the scope that owns them: a
    /// pattern binding is dropped when the block or arm that bound it ends.
    pub(in crate::lower) fn declare_pattern_bindings(
        &mut self,
        pattern: HirPatternId,
    ) -> Vec<LocalId> {
        let mut definitions = Vec::new();
        self.collect_binding_defs(pattern, &mut definitions);
        let mut locals = Vec::with_capacity(definitions.len());
        for definition in definitions {
            if let Some(local) = self.local_of.get(&definition) {
                locals.push(*local);
                continue;
            }
            let data = self.hir.definitions().get(definition);
            let ty = self.expr_or_local_ty(definition);
            let local = self.push_local(LocalDecl {
                ty,
                name: Some(data.name),
                kind: LocalKind::Binding,
                span: data.span,
            });
            self.local_of.insert(definition, local);
            locals.push(local);
        }
        locals
    }

    fn collect_binding_defs(&self, pattern: HirPatternId, out: &mut Vec<DefId>) {
        match &self.body.pattern(pattern).kind {
            PatternKind::Binding { def, pattern, .. } => {
                out.push(*def);
                if let Some(pattern) = pattern {
                    self.collect_binding_defs(*pattern, out);
                }
            }
            PatternKind::Reference { pattern, .. } => {
                self.collect_binding_defs(*pattern, out);
            }
            PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => {
                for (_, field) in fields {
                    self.collect_binding_defs(*field, out);
                }
            }
            PatternKind::Tuple(elements) => {
                for element in elements {
                    self.collect_binding_defs(*element, out);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for element in prefix.iter().chain(suffix) {
                    self.collect_binding_defs(*element, out);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.collect_binding_defs(*alternative, out);
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Error => {}
        }
    }

    /// Declares a `for` pattern's bindings once, before the loop, and returns
    /// their locals.
    ///
    /// The loop body owns them: every iteration binds them again and leaving the
    /// body drops the previous iteration's values.
    pub(in crate::lower) fn declare_for_pattern(&mut self, pattern: HirPatternId) -> Vec<LocalId> {
        self.declare_pattern_bindings(pattern)
    }

    /// Lowers one iteration's pattern, jumping to `success` when it matches and
    /// to `fail` when an alternative does not.
    ///
    /// Type checking proves the pattern irrefutable, but a failed alternative
    /// still has a defined destination: the increment block skips the body, so
    /// error recovery cannot produce an invalid loop. Every alternative uses
    /// the shared expansion, so an `@` binding over an or-pattern binds the
    /// value on every branch.
    pub(in crate::lower) fn lower_for_pattern(
        &mut self,
        pattern: HirPatternId,
        place: Place,
        ty: seal_ty::TyId,
        fail: BasicBlockId,
        success: BasicBlockId,
        span: Span,
    ) {
        let alternatives = self.expand_pattern(pattern);
        if alternatives.is_empty() {
            self.terminate_goto(fail, span);
            return;
        }
        let mut entries = Vec::new();
        for _ in 0..alternatives.len().saturating_sub(1) {
            entries.push(self.new_block());
        }
        for (index, alternative) in alternatives.iter().enumerate() {
            if index > 0 {
                self.current = entries.get(index - 1).copied();
            }
            let alternative_fail = entries.get(index).copied().unwrap_or(fail);
            let mut bindings = Vec::new();
            self.lower_flat_pattern(
                alternative,
                place.clone(),
                ty,
                alternative_fail,
                &mut bindings,
            );
            self.bind_all(&bindings, span);
            self.terminate_goto(success, span);
        }
    }
}
