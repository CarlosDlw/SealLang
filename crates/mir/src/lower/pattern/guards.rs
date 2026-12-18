//! Guard lowering and arm-level guard failure routing.

use seal_def::DefId;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_typeck::BindingMode;

use super::super::{BodyLowering, GuardBinding};
use crate::body::GuardRegion;
use crate::id::BasicBlockId;
use crate::place::Place;
use crate::terminator::{SwitchTarget, TerminatorKind};

impl BodyLowering<'_> {
    /// Lowers a guard and commits the arm's bindings only on success.
    ///
    /// A guard failure jumps to `fail`, which is the next arm of the match.
    /// It is never the next alternative of the same arm: an overlapping
    /// alternative must not retry the guard, because the guard ran once for the
    /// arm that matched. No binding is materialized before the guard; accesses
    /// through its binding locals are redirected to the matched source places.
    /// All bindings are materialized in the success block, so a failed guard
    /// never moves the scrutinee.
    pub(in crate::lower) fn lower_guarded_arm(
        &mut self,
        bindings: &[(DefId, Place)],
        guard: HirExprId,
        fail: BasicBlockId,
        span: Span,
    ) {
        let start = self
            .current
            .expect("a guarded arm follows a reachable pattern match");
        let mut active = self.guard_bindings.clone();
        for (definition, place) in bindings {
            let local_ty = self.expr_or_local_ty(*definition);
            let mode = self
                .typeck
                .binding_mode(*definition)
                .unwrap_or(BindingMode::Value);
            let source_ty = match mode {
                BindingMode::Value => local_ty,
                BindingMode::Ref(_) => self
                    .hir
                    .ty_ctxt()
                    .ref_parts(local_ty)
                    .map(|(_, pointee)| pointee)
                    .unwrap_or(local_ty),
            };
            active.insert(
                *definition,
                GuardBinding {
                    place: place.clone(),
                    source_ty,
                    mode,
                },
            );
        }
        let previous = std::mem::replace(&mut self.guard_bindings, active);

        let guard_operand = self.lower_operand(guard);
        self.guard_bindings = previous;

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
        let mut binding_locals = Vec::with_capacity(bindings.len());
        let mut sources = Vec::with_capacity(bindings.len());
        let mut exclusive_reference_sources = Vec::with_capacity(bindings.len());
        for (definition, place) in bindings {
            let local = *self
                .local_of
                .get(definition)
                .expect("every pattern binding received a MIR local");
            binding_locals.push(local);
            sources.push(place.clone());
            let exclusive = matches!(
                self.typeck.binding_mode(*definition),
                Some(BindingMode::Ref(seal_ty::RefKind::Exclusive))
            );
            exclusive_reference_sources.push(exclusive);
        }
        self.guard_regions.push(GuardRegion {
            start,
            success: pass,
            failure: fail,
            bindings: binding_locals,
            sources,
            exclusive_reference_sources,
        });
        self.current = Some(pass);
        self.bind_all(bindings, span);
    }
}
