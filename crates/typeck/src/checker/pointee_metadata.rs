//! Shared checks for a pointer whose pointee metadata is not statically known.
//!
//! A relaxed type parameter may be `i32`, `str`, `[T]`, or `dyn Trait` after
//! substitution, so a pointer to it may be thin or fat. Every operation that
//! reads the pointer representation, discards its metadata, or needs the
//! pointee's layout goes through this module, so the generic body reports one
//! `E3108` instead of cascading into a later storage or codegen error.

use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::{PointerMetadata, TyId};

use super::Checker;

impl Checker<'_> {
    /// Returns `true` when `pointee` is a relaxed type parameter, so a pointer
    /// to it may be thin or fat after substitution.
    pub(super) fn is_dependent_pointee(&self, pointee: TyId) -> bool {
        matches!(
            self.hir.ty_ctxt().pointer_metadata(pointee),
            PointerMetadata::Dependent(_)
        )
    }

    /// Reports that `operation` needs the pointee's concrete metadata.
    ///
    /// The caller must not report another diagnostic for the same operation:
    /// this is the single cause, and later checks see the error type instead.
    pub(super) fn report_dependent_metadata(&self, span: Span, pointee: TyId, operation: &str) {
        self.error(
            codes::E3108,
            span,
            format!(
                "{operation} needs the pointee's concrete metadata, but `{}` is a relaxed type parameter",
                self.ty_text(pointee)
            ),
        )
        .help(
            "add a `Sized` bound, specialize the pointee with a concrete type, or use a pointer \
             whose pointee is concrete",
        )
        .emit();
    }
}
