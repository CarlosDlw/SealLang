//! Resolution of the `Deref` and `DerefMut` protocols.
//!
//! A custom dereference is resolved once by type checking and recorded as a
//! protocol call. MIR lowering replays that call; later phases never repeat
//! trait lookup. The protocol machinery is shared with custom indexing, so the
//! operator has no private candidate table.
//!
//! Only the explicit `*` operator is resolved here in phase 1. Method and field
//! autoderef build on the same helper in later phases.

use seal_error_codes as codes;
use seal_hir::{Protocol, ProtocolMethod};
use seal_span::Span;
use seal_ty::{RefKind, TyId, TyKind};

use super::Checker;
use crate::results::ProtocolCall;

/// One resolved custom dereference.
pub(super) struct ResolvedDeref {
    /// The call that produces the reference to the target.
    pub(super) call: ProtocolCall,
    /// The normalized target type.
    pub(super) target: TyId,
    /// The reference kind produced by the call.
    pub(super) kind: RefKind,
}

/// The result of looking for a custom dereference.
pub(super) enum DerefResolution {
    /// The protocol call was resolved and recorded.
    Found(ResolvedDeref),
    /// No visible implementation exists.
    Missing,
    /// An implementation exists, but its declaration is malformed.
    Failed,
}

impl Checker<'_> {
    /// Resolves one `Deref` or `DerefMut` call for `ty`.
    ///
    /// Returns [`DerefResolution::Missing`] when no implementation is visible.
    /// The caller decides whether that is a missing `Deref` or a missing
    /// `DerefMut` diagnostic.
    pub(super) fn resolve_deref(
        &mut self,
        ty: TyId,
        exclusive: bool,
        span: Span,
    ) -> DerefResolution {
        let protocol = if exclusive {
            Protocol::DerefMut
        } else {
            Protocol::Deref
        };
        let expected_kind = if exclusive {
            RefKind::Exclusive
        } else {
            RefKind::Shared
        };
        let defs = self.hir.protocol_defs();
        let trait_def = defs.trait_def(protocol);
        let method = if exclusive {
            ProtocolMethod::DerefMut
        } else {
            ProtocolMethod::Deref
        };
        let method_def = defs.method(protocol, method);
        let method_name = self.hir.definitions().name(method_def);
        let mut candidates = self.protocol_candidates(ty, trait_def, method_name, true);
        let Some(candidate) = candidates.pop() else {
            return DerefResolution::Missing;
        };
        let Some(mut call) = self.build_protocol_call(&candidate, ty, span) else {
            return DerefResolution::Failed;
        };

        let return_ty = self.normalize_deep(call.method.ret_ty);
        let Some((kind, target)) = self.hir.ty_ctxt().ref_parts(return_ty) else {
            self.error(
                codes::E3039,
                span,
                format!(
                    "`{}::{}` did not return a reference to its target",
                    protocol.name(),
                    method.name()
                ),
            )
            .help("the protocol declaration requires a pointer to `Target`")
            .emit();
            return DerefResolution::Failed;
        };
        if kind != expected_kind {
            self.error(
                codes::E3039,
                span,
                format!(
                    "`{}::{}` returned `{}`, but `{}` requires a `{}` reference",
                    protocol.name(),
                    method.name(),
                    self.ty_text(return_ty),
                    protocol.name(),
                    if expected_kind.is_exclusive() {
                        "mutable"
                    } else {
                        "shared"
                    }
                ),
            )
            .help("implement the protocol method with the receiver and return type it declares")
            .emit();
            return DerefResolution::Failed;
        }

        let target = self.normalize_deep(target);
        if self.contains_infer(target)
            || matches!(self.hir.ty_ctxt().kind(target), TyKind::Projection { .. })
        {
            self.error(
                codes::E3129,
                span,
                format!(
                    "cannot resolve the associated type `Target` of `{}`",
                    self.ty_text(ty)
                ),
            )
            .help("bind `Target` in the trait bound, or use a concrete implementation")
            .emit();
            return DerefResolution::Failed;
        }
        call.method.ret_ty = return_ty;
        DerefResolution::Found(ResolvedDeref { call, target, kind })
    }

    /// Returns `true` when `ty` has a visible `Deref` implementation.
    ///
    /// This is only used to distinguish `E3133` (a shared implementation exists
    /// but the exclusive operation needs `DerefMut`) from `E3012` (no canonical
    /// dereference target at all).
    pub(super) fn has_shared_deref(&mut self, ty: TyId) -> bool {
        let defs = self.hir.protocol_defs();
        let trait_def = defs.trait_def(Protocol::Deref);
        let method_def = defs.method(Protocol::Deref, ProtocolMethod::Deref);
        let method_name = self.hir.definitions().name(method_def);
        !self
            .protocol_candidates(ty, trait_def, method_name, true)
            .is_empty()
    }

    /// Reports a read that would move a non-`Copy` value out of a dereference.
    pub(super) fn report_move_out_of_deref(&mut self, value: TyId, span: Span) {
        self.error(
            codes::E3134,
            span,
            format!(
                "cannot move a value of type `{}` out of a dereference",
                self.ty_text(value)
            ),
        )
        .help("borrow the target instead, or use an owner operation such as `Box::into_inner`")
        .emit();
    }
}
