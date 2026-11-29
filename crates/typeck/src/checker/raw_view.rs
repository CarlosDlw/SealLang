//! The unsafe `raw_view(pointer)` builtin.
//!
//! The builtin copies a raw pointer's representation into an ordinary
//! reference without attaching an owner loan. It supports a sized pointee, the
//! fat `str`, slice, and trait-object shapes, and a type parameter whose
//! concrete instance is checked again after monomorphization. The unsafe caller
//! owns the liveness, alignment, initialization, metadata, and aliasing
//! contract.

use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{RawPtrKind, RefKind, TyCtxt, TyId, TyKind};

use super::Checker;
use super::flow::Flow;

impl Checker<'_> {
    /// Types `unsafe { raw_view(pointer) }`.
    ///
    /// The source is inferred exactly once and must be a raw pointer. Its
    /// pointee must have a reference representation: a sized type, `str`, a
    /// slice, a trait object, or a type parameter. A parameter is accepted here
    /// and resolved per instance by monomorphization, which rejects an opaque or
    /// C-signature concrete pointee. The source kind selects the result kind, so
    /// a shared raw pointer never becomes a mutable view implicitly.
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

        let source_span = self.body().expr(source).span;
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
            .help("use a sized pointee, `str`, `[T]`, `dyn Trait`, or a type parameter")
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
    /// Fat concrete pointees are supported because their two-word
    /// representation is copied unchanged. A dependent parameter is accepted
    /// because monomorphization substitutes its concrete argument and validates
    /// the resulting source, place, and result. Opaque and C-signature storage
    /// have no reference representation, and `Never`, `Error`, and unresolved
    /// inference have no concrete layout to copy.
    fn raw_view_pointee_supported(&self, pointee: TyId) -> bool {
        raw_view_pointee_supported(self.hir.ty_ctxt(), pointee)
    }
}

/// Returns whether `raw_view` can copy a reference representation for
/// `pointee`.
///
/// The check is shared with tests so a pointee that cannot be named in source,
/// such as `Never` or an unresolved inference variable, still has an explicit
/// rejection test.
pub(crate) fn raw_view_pointee_supported(tcx: &TyCtxt, pointee: TyId) -> bool {
    tcx.reference_pointee_supported(pointee)
}
