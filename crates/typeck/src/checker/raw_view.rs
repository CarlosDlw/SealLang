//! The unsafe `raw_view(pointer)` builtin.
//!
//! The builtin copies a raw pointer's representation into an ordinary
//! reference without attaching an owner loan. This first slice supports a
//! sized pointee; fat and dependent pointees are added in later phases. The
//! unsafe caller owns the liveness, alignment, initialization, metadata, and
//! aliasing contract.

use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{RawPtrKind, RefKind, TyId, TyKind};

use super::Checker;
use super::flow::Flow;

impl Checker<'_> {
    /// Types `unsafe { raw_view(pointer) }`.
    ///
    /// The source is inferred exactly once and must be a raw pointer. Its
    /// pointee must have a reference representation that this slice supports:
    /// a sized type. Opaque, C-signature, `Never`, error, inference, and the
    /// unsized forms are rejected until their representation-copy paths are
    /// implemented. The source kind selects the result kind, so a shared raw
    /// pointer never becomes a mutable view implicitly.
    pub(super) fn check_raw_view(
        &mut self,
        source: HirExprId,
        span: Span,
        flow: &mut Flow,
    ) -> TyId {
        let source_ty = self.infer_expr(source, None, flow);
        if self.is_error(source_ty) {
            return self.error_ty();
        }

        if self.unsafe_depth == 0 {
            self.error(
                codes::E3070,
                span,
                "creating a raw view requires an `unsafe` block",
            )
            .help(
                "wrap the call in `unsafe { ... }` and establish the pointee's liveness, \
                 alignment, initialization, metadata, and aliasing contract",
            )
            .emit();
            return self.error_ty();
        }

        let source_span = self.hir.expr(source).span;
        let TyKind::RawPtr { kind, pointee } = self.hir.ty_ctxt().kind(source_ty) else {
            self.error(
                codes::E3109,
                source_span,
                format!(
                    "`raw_view` requires a raw pointer, found `{}`",
                    self.ty_text(source_ty)
                ),
            )
            .help("cast the address to `*raw T` or `*raw mut T` before creating the view")
            .emit();
            return self.error_ty();
        };

        if !self.raw_view_pointee_supported(pointee) {
            self.error(
                codes::E3109,
                source_span,
                format!(
                    "`raw_view` cannot view the unsupported pointee type `{}`",
                    self.ty_text(pointee)
                ),
            )
            .help("use a sized pointee")
            .emit();
            return self.error_ty();
        }

        let kind = match kind {
            RawPtrKind::Const => RefKind::Shared,
            RawPtrKind::Mut => RefKind::Exclusive,
        };
        self.ref_ty(kind, pointee)
    }

    /// Returns whether this slice can copy a reference representation for
    /// `pointee`.
    ///
    /// The thin vertical slice deliberately excludes every fat pointee and
    /// every dependent parameter. The later phases widen this table together
    /// with MIR, monomorphization, codegen, and the documentation.
    fn raw_view_pointee_supported(&self, pointee: TyId) -> bool {
        match self.hir.ty_ctxt().kind(pointee) {
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Param(_)
            | TyKind::Opaque { .. }
            | TyKind::FnSig(_)
            | TyKind::Never
            | TyKind::Error
            | TyKind::Infer(_) => false,
            _ => self.is_sized(pointee),
        }
    }
}
