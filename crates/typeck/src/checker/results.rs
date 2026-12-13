//! Expression results recorded against the body being checked.
//!
//! An expression id is an index into the arena of the body that owns it, so a
//! result is only meaningful together with that body. The checker knows both
//! while it types a node, and these wrappers add the body so no call site has
//! to repeat it.

use seal_hir::{BodyId, HirExprId};
use seal_ty::{CastKind, ConstRef, Instance, TyId};

use super::Checker;
use crate::results::{
    Coercion, DerefCoercion, EqualityCall, IndexProtocol, IterationProtocol, ProtocolCall,
    ResolvedCall, ResolvedMethod, ResolvedPlace, TryExpression,
};

impl Checker<'_> {
    /// Returns the key of an expression of the body being checked.
    fn body_of_expr(&self) -> BodyId {
        self.body_id()
    }

    pub(super) fn record_expr(&mut self, expr: HirExprId, ty: TyId) {
        let body = self.body_of_expr();
        self.results.record_expr(body, expr, ty);
    }

    pub(super) fn record_place(&mut self, expr: HirExprId, place: ResolvedPlace) {
        let body = self.body_of_expr();
        self.results.record_place(body, expr, place);
    }

    pub(super) fn record_deref_chain(&mut self, expr: HirExprId, chain: Vec<ProtocolCall>) {
        let body = self.body_of_expr();
        self.results.record_deref_chain(body, expr, chain);
    }

    pub(super) fn record_method(&mut self, expr: HirExprId, method: ResolvedMethod) {
        let body = self.body_of_expr();
        self.results.record_method(body, expr, method);
    }

    pub(super) fn record_index_protocol(&mut self, expr: HirExprId, protocol: IndexProtocol) {
        let body = self.body_of_expr();
        self.results.record_index_protocol(body, expr, protocol);
    }

    pub(super) fn record_equality(&mut self, expr: HirExprId, call: EqualityCall) {
        let body = self.body_of_expr();
        self.results.record_equality(body, expr, call);
    }

    pub(super) fn record_try_expression(&mut self, expr: HirExprId, protocol: TryExpression) {
        let body = self.body_of_expr();
        self.results.record_try_expression(body, expr, protocol);
    }

    pub(super) fn record_iteration(&mut self, source: HirExprId, protocol: IterationProtocol) {
        let body = self.body_of_expr();
        self.results.record_iteration(body, source, protocol);
    }

    pub(super) fn record_instantiation(&mut self, expr: HirExprId, instance: Instance) {
        let body = self.body_of_expr();
        self.results.record_instantiation(body, expr, instance);
    }

    pub(super) fn record_function_address(&mut self, expr: HirExprId, instance: Instance) {
        let body = self.body_of_expr();
        self.results.record_function_address(body, expr, instance);
    }

    pub(super) fn record_assoc_const(&mut self, expr: HirExprId, reference: ConstRef) {
        let body = self.body_of_expr();
        self.results.record_assoc_const(body, expr, reference);
    }

    pub(super) fn record_coercion(&mut self, expr: HirExprId, coercion: Coercion) {
        let body = self.body_of_expr();
        self.results.record_coercion(body, expr, coercion);
    }

    pub(super) fn record_deref_coercion(&mut self, expr: HirExprId, coercion: DerefCoercion) {
        let body = self.body_of_expr();
        self.results.record_deref_coercion(body, expr, coercion);
    }

    pub(super) fn record_cast(&mut self, expr: HirExprId, kind: CastKind) {
        let body = self.body_of_expr();
        self.results.record_cast(body, expr, kind);
    }

    pub(super) fn record_offset_path(&mut self, expr: HirExprId, path: Vec<usize>) {
        let body = self.body_of_expr();
        self.results.record_offset_path(body, expr, path);
    }

    pub(super) fn record_call(&mut self, expr: HirExprId, call: ResolvedCall) {
        let body = self.body_of_expr();
        self.results.record_call(body, expr, call);
    }
}
