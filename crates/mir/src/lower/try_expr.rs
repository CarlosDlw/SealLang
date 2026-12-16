//! MIR lowering of postfix propagation.
//!
//! `carrier?` consumes the carrier through `Try::branch`, switches on the
//! returned `ControlFlow`, and either moves the successful payload into the
//! destination or converts the residual with `FromResidual::from_residual` and
//! returns it. Both calls and the `ControlFlow` layout come from the type
//! checker; lowering never repeats protocol lookup.
//!
//! The `ControlFlow` temporary is handed to the body instead of the statement:
//! it is not a value with a destructor of its own, and one of its payloads was
//! moved into the destination or the conversion. Dropping the temporary would
//! drop the moved payload again. The inactive payload is not a value at all:
//! only the variant produced by `branch` is initialized.

use seal_def::DefId;
use seal_hir::HirExprId;
use seal_index::Idx;
use seal_span::Span;
use seal_ty::{Instance, TyKind, VariantIdx};
use seal_typeck::TryCall;

use super::BodyLowering;
use crate::operand::Operand;
use crate::place::Place;
use crate::rvalue::{CallTarget, Rvalue};
use crate::terminator::{SwitchTarget, TerminatorKind};

impl BodyLowering<'_> {
    /// Lowers `carrier?` into a branch call, a discriminant switch, and a
    /// residual return path.
    pub(super) fn lower_try(
        &mut self,
        expr: HirExprId,
        operand: HirExprId,
        dest: Option<Place>,
        span: Span,
    ) {
        let protocol = self
            .typeck
            .try_expression(expr)
            .cloned()
            .unwrap_or_else(|| {
                panic!("try expression {expr:?} has no checked protocol; this is a compiler bug")
            });

        let carrier = self.lower_operand(operand);
        let control_flow = self.new_temp(protocol.control_flow_ty, span);
        let branch_target = self.try_call_target(&protocol.branch, self.branch_method());
        let operand_span = self.body.expr(operand).span;
        self.assign_rvalue(
            control_flow.clone(),
            Rvalue::Call {
                target: branch_target,
                span,
                args: vec![carrier],
                arg_spans: vec![operand_span],
            },
            span,
        );
        // The active payload leaves this temporary below. The inactive payload
        // was never initialized, so the temporary has nothing left to drop.
        if let Some(local) = control_flow.local_id() {
            self.hand_over_temp(local);
        }

        let tag_ty = self
            .hir
            .ty_ctxt()
            .lookup(TyKind::Uint(seal_ty::UintTy::U32))
            .expect("HIR lowering interns every primitive type");
        let tag = self.new_temp(tag_ty, span);
        self.assign_rvalue(
            tag.clone(),
            Rvalue::Discriminant(control_flow.clone()),
            span,
        );

        let continue_block = self.new_block();
        let break_block = self.new_block();
        self.terminate(
            TerminatorKind::SwitchInt {
                discriminant: Operand::Copy(tag),
                targets: vec![SwitchTarget {
                    value: protocol.break_variant as u128,
                    target: break_block,
                }],
                otherwise: continue_block,
            },
            span,
        );

        self.current = Some(continue_block);
        let output_place = self.control_flow_field(
            &control_flow,
            protocol.continue_variant,
            protocol.continue_field,
        );
        let output = self.place_operand(output_place, protocol.output_ty);
        // A discarded `?` still owns its output until the statement ends. The
        // temporary makes that drop visible to the normal temporary handling.
        let output_dest = dest.unwrap_or_else(|| self.new_temp(protocol.output_ty, span));
        self.assign_operand(output_dest, output, span);

        self.current = Some(break_block);
        let residual_place =
            self.control_flow_field(&control_flow, protocol.break_variant, protocol.break_field);
        let residual = self.place_operand(residual_place, protocol.residual_ty);
        let target =
            self.try_call_target(&protocol.from_residual, self.residual_conversion_method());
        self.assign_rvalue(
            self.return_place(),
            Rvalue::Call {
                target,
                span,
                args: vec![residual],
                arg_spans: vec![span],
            },
            span,
        );
        // The return value is already in place. The statement's own temporaries
        // die first, then every scope being exited.
        self.drop_statement_temps(span);
        self.drop_scopes_down_to(0, span);
        self.terminate(TerminatorKind::Return, span);

        // The failure path ended the frame; lowering continues on the success
        // path, which the caller extends with the rest of the expression.
        self.current = Some(continue_block);
    }

    /// Builds the call target recorded for `branch` or `from_residual`.
    ///
    /// A concrete implementation is a direct call. A bound stays symbolic until
    /// monomorphization substitutes the implementing type.
    fn try_call_target(&self, call: &TryCall, method: DefId) -> CallTarget {
        let substs = self.hir.ty_ctxt().generic_substs(&call.parameters);
        match call.instance {
            Some(function) => CallTarget::Direct {
                instance: Instance::new(function, substs),
                parameters: 1,
            },
            None => {
                debug_assert!(
                    call.symbolic.is_some(),
                    "a symbolic protocol call must carry its trait reference"
                );
                CallTarget::TraitMethod {
                    instance: Instance::new(method, substs),
                    parameters: 1,
                }
            }
        }
    }

    /// Returns the field place named by a recorded `ControlFlow` layout.
    fn control_flow_field(&self, place: &Place, variant: usize, field: usize) -> Place {
        let definition = self.hir.ty_ctxt().adt(self.hir.control_flow_adt());
        let variant = VariantIdx::from_usize(variant);
        let field = definition
            .variant(variant)
            .and_then(|definition| definition.fields.get(field))
            .map(|definition| definition.def)
            .unwrap_or_else(|| {
                panic!(
                    "the built-in `ControlFlow` has no variant {variant:?} field {field}; \
                     this is a compiler bug"
                )
            });
        place.clone().variant_field(variant, field)
    }

    fn branch_method(&self) -> DefId {
        self.hir
            .protocol_defs()
            .method(seal_hir::Protocol::Try, seal_hir::ProtocolMethod::Branch)
    }

    fn residual_conversion_method(&self) -> DefId {
        self.hir.protocol_defs().method(
            seal_hir::Protocol::FromResidual,
            seal_hir::ProtocolMethod::FromResidual,
        )
    }
}
