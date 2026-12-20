//! The core-private `__drop_in_place` intrinsic.
//!
//! The public wrapper is `core::ptr::drop_in_place<T: ?Sized>(pointer: *mut T)`.
//! Type checking requires the exclusive reference that wrapper declares and
//! accepts every pointee whose reference representation has a runtime drop plan:
//! a sized type, `str`, a slice, a trait object, a custom DST, or a relaxed
//! parameter whose concrete argument is checked after monomorphization.
//!
//! The operation consumes no Seal owner, so it does not follow the move rules
//! of `drop` and `mem::forget`; the pointer value is simply read once.

use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{RefKind, TyId, TyKind};

use super::Checker;
use super::flow::Flow;

impl Checker<'_> {
    /// Checks `__drop_in_place(pointer)` and returns `()`.
    pub(super) fn check_drop_in_place(
        &mut self,
        pointer: HirExprId,
        span: Span,
        flow: &mut Flow,
    ) -> TyId {
        let pointer_ty = self.infer_expr(pointer, None, flow);
        if self.is_error(pointer_ty) {
            return self.error_ty();
        }
        let TyKind::Ref { kind, pointee, .. } = self.hir.ty_ctxt().kind(pointer_ty) else {
            self.error(
                codes::E3075,
                span,
                format!(
                    "`drop_in_place` requires an exclusive reference, found `{}`",
                    self.ty_text(pointer_ty)
                ),
            )
            .help("pass a `*mut T` reference, as `drop_in_place(pointer)` does")
            .emit();
            return self.error_ty();
        };
        if kind != RefKind::Exclusive {
            self.error(
                codes::E3075,
                span,
                format!(
                    "`drop_in_place` requires an exclusive reference, found `{}`",
                    self.ty_text(pointer_ty)
                ),
            )
            .help("declare the reference as `*mut T`; dropping mutates the pointee")
            .emit();
            return self.error_ty();
        }
        if self.is_error(pointee) {
            return self.error_ty();
        }
        if !self.hir.ty_ctxt().reference_pointee_supported(pointee) {
            self.error(
                codes::E3118,
                span,
                format!(
                    "`drop_in_place` cannot drop `{}`, which has no runtime layout",
                    self.ty_text(pointee)
                ),
            )
            .help("C owns the layout of an opaque type or function signature")
            .emit();
            return self.error_ty();
        }
        if self.in_const_context() {
            self.report_non_const_call(span, Some("drop_in_place"));
        }
        self.hir.ty_ctxt().unit_ty()
    }
}
