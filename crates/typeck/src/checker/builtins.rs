//! Control-flow and introspection built-ins.
//!
//! `panic` and `exit` diverge: their type is `!`, so they fit any expression
//! position. The equality assertions reuse the ordinary equality rules, which
//! read both operands without moving them. Introspection queries never evaluate
//! their type argument, but `type_of(value)` still checks and reads its operand
//! so a side effect in the value expression is not silently skipped.

use seal_ast::BinaryOp;
use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use super::Checker;
use super::flow::Flow;

impl Checker<'_> {
    /// Checks `assert_eq(left, right)` and `assert_ne(left, right)`.
    ///
    /// The operands follow exactly the same rules as `==` and `!=`: both are
    /// read, the left type selects the comparison, and the right operand must
    /// match it. The comparison itself is recorded against the assertion, so
    /// lowering runs the same call the operator would. The call produces `()`.
    pub(super) fn check_equality_assert(
        &mut self,
        expr: HirExprId,
        lhs: HirExprId,
        rhs: HirExprId,
        equal: bool,
        flow: &mut Flow,
    ) -> TyId {
        let op = if equal { BinaryOp::Eq } else { BinaryOp::Ne };
        self.check_binary(expr, op, lhs, rhs, None, flow);
        self.unit()
    }

    /// Checks `panic(message)` and types it as `!`.
    pub(super) fn check_panic(&mut self, message: HirExprId, flow: &mut Flow) -> TyId {
        let expected = self.str_ref_ty();
        self.check_expr(message, expected, flow);
        self.never()
    }

    /// Checks `exit(code)` and types it as `!`.
    pub(super) fn check_exit(&mut self, code: HirExprId, flow: &mut Flow) -> TyId {
        let expected = self.i32_ty();
        self.check_expr(code, expected, flow);
        self.never()
    }

    /// Types `type_name::<T>()` as `*str`.
    pub(super) fn check_type_name(&self) -> TyId {
        self.str_ref_ty()
    }

    /// Types a caller location query.
    ///
    /// A direct call to `core::source::location` carries the wrapper's declared
    /// return type, so it produces `core::source::Location` with no wrapper call.
    /// The private `__location` helper has no declaration and produces the tuple
    /// `(*str, u32, u32)` its wrapper body destructures.
    pub(super) fn check_caller_location(&self, location_ty: Option<TyId>) -> TyId {
        if let Some(ty) = location_ty {
            return ty;
        }
        let elements = [self.str_ref_ty(), self.u32_ty(), self.u32_ty()];
        self.hir.ty_ctxt().tuple_ty(&elements)
    }

    /// Types `core::source::module_path()` as `*str`.
    pub(super) fn check_module_path(&self) -> TyId {
        self.str_ref_ty()
    }

    /// Types `needs_drop::<T>()` as `bool`.
    ///
    /// The answer depends on the concrete instantiation, so type checking does
    /// not evaluate it here. It needs no layout, so unsized types are accepted.
    pub(super) fn check_needs_drop(&self, ty: TyId) -> TyId {
        if self.is_error(ty) {
            return self.error_ty();
        }
        self.bool_ty()
    }

    /// Checks `size_of_val(value)` and `align_of_val(value)` as `usize`.
    ///
    /// The operand must be a reference or raw pointer. Its pointee may be
    /// sized, `str`, a slice, a trait object, or a relaxed parameter; the
    /// concrete answer is computed after monomorphization. Opaque types and C
    /// signatures have no runtime layout even though their pointers are thin.
    pub(super) fn check_value_layout(
        &mut self,
        operand: HirExprId,
        span: Span,
        name: &str,
        flow: &mut Flow,
    ) -> TyId {
        let pointer = self.infer_expr(operand, None, flow);
        if self.is_error(pointer) {
            return self.error_ty();
        }
        let pointee = match self.hir.ty_ctxt().kind(pointer) {
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => pointee,
            _ => {
                self.error(
                    codes::E3118,
                    span,
                    format!(
                        "`{name}` requires a reference or raw pointer, found `{}`",
                        self.ty_text(pointer)
                    ),
                )
                .help("pass a pointer, as in `&value`, `*str`, or `*[T]`")
                .emit();
                return self.error_ty();
            }
        };
        if self.is_error(pointee) {
            return self.error_ty();
        }
        if matches!(
            self.hir.ty_ctxt().kind(pointee),
            TyKind::Opaque { .. } | TyKind::FnSig(_)
        ) {
            self.error(
                codes::E3118,
                span,
                format!(
                    "`{name}` cannot inspect `{}`, which has no runtime layout",
                    self.ty_text(pointee)
                ),
            )
            .help("C owns the layout of an opaque type or function signature")
            .emit();
            return self.error_ty();
        }
        self.usize_ty()
    }

    /// Checks `type_of(value)` and types it as `*str`.
    ///
    /// The operand is read, not moved, exactly like an equality operand. Its
    /// static type is printed at run time.
    pub(super) fn check_type_of(&mut self, operand: HirExprId, flow: &mut Flow) -> TyId {
        let _ = self.infer_expr_mode(operand, None, flow, super::PlaceMode::Borrow);
        self.str_ref_ty()
    }

    /// Checks a `size_of` or `align_of` query and types it as `usize`.
    ///
    /// The queried type must be sized and its layout must fit the target address
    /// space. `storage_ty` already applies exactly those rules and reports the
    /// established unsized-value and oversized-array diagnostics.
    pub(super) fn check_type_layout(&mut self, ty: TyId, span: Span, query: &str) -> TyId {
        if self.is_error(ty) {
            return self.error_ty();
        }
        if self.type_depends_on_const(ty) {
            self.error(
                codes::E3159,
                span,
                format!(
                    "`{query}` needs a concrete type, but `{}` depends on a generic const parameter",
                    self.ty_text(ty)
                ),
            )
            .help("instantiate the const parameter or use a concrete length in this query")
            .emit();
            return self.error_ty();
        }
        self.storage_ty(ty, span, query);
        self.usize_ty()
    }
}
