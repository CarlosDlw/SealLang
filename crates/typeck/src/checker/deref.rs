//! Resolution of the `Deref` and `DerefMut` protocols.
//!
//! A custom dereference is resolved once by type checking and recorded as a
//! protocol call. MIR lowering replays that call; later phases never repeat
//! trait lookup. The protocol machinery is shared with custom indexing, so the
//! operator has no private candidate table.
//!
//! The explicit `*` operator, method autoderef, and field/tuple autoderef all
//! resolve their protocol steps through this module.

use seal_error_codes as codes;
use seal_hir::{HirExprId, Protocol, ProtocolMethod};
use seal_span::Span;
use seal_ty::{RawPtrKind, RefKind, TyId, TyKind};

use super::Checker;
use crate::results::{DerefStep, ProtocolCall, ResolvedPlace};

/// The maximum number of reference and protocol steps in an autoderef chain.
pub(super) const MAX_AUTODEREF_STEPS: usize = 16;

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

/// What a field probe found on one autoderef layer.
pub(super) enum FieldProbe<T> {
    /// The member exists on this layer; the value carries what the caller needs.
    Found(T),
    /// The layer is an aggregate that does not declare the requested member.
    Missing(TyId),
    /// The layer cannot declare this kind of member; keep following `Deref`.
    Skip,
    /// The probe reported a diagnostic and the search must stop.
    Failed,
}

/// The base expression of a field or tuple-field access.
pub(super) struct FieldBase<'a> {
    /// The base expression, used for diagnostics and writability.
    pub(super) expr: HirExprId,
    /// The declared type of the base expression.
    pub(super) ty: TyId,
    /// The resolved place of the base, when it has one.
    pub(super) place: Option<&'a ResolvedPlace>,
    /// How diagnostics name the requested member.
    pub(super) target: &'a str,
}

/// The outcome of the field autoderef search.
pub(super) enum FieldChain<T> {
    /// The member was found at this layer.
    Found {
        /// The value produced by the probe.
        value: T,
        /// The reference and protocol steps from the base type.
        steps: Vec<DerefStep>,
    },
    /// No layer declares the member.
    Missing {
        /// The innermost aggregate inspected without finding it, if any.
        candidate: Option<TyId>,
    },
    /// A diagnostic was already reported.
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

    /// Searches the base type, then each `Deref` target, for a field or tuple
    /// element.
    ///
    /// Layer zero is the base type. Checked-reference layers are peeled first
    /// and their kind accumulates, so exclusive access is requested only while
    /// the whole path stays exclusive. Raw pointers are never peeled. The probe
    /// runs on every owned layer and stops the walk when it finds the member.
    pub(super) fn field_chain<T>(
        &mut self,
        base: FieldBase<'_>,
        exclusive: bool,
        span: Span,
        mut probe: impl FnMut(&mut Self, TyId) -> FieldProbe<T>,
    ) -> FieldChain<T> {
        let FieldBase {
            expr: base_expr,
            ty: base_ty,
            place: base_place,
            target,
        } = base;
        let mut current = base_ty;
        let mut steps = Vec::new();
        let mut seen = vec![self.resolve_deep(base_ty)];
        let mut effective_exclusive = exclusive;
        // Whether the place produced by the steps so far can be borrowed
        // exclusively. The base binding must be `mut` only when the chain takes
        // a mutable borrow of that place directly; a `*mut` reference grants
        // exclusive access without making its own binding mutable.
        let mut writable = match base_place {
            Some(place) if place.contains_raw_deref() => place.raw_deref == Some(RawPtrKind::Mut),
            Some(place) if place.contains_deref() => place.deref == Some(RefKind::Exclusive),
            Some(place) => self.root_is_writable(place.root),
            None => true,
        };
        let mut candidate = None;
        loop {
            while let TyKind::Ref { kind, pointee, .. } = self.hir.ty_ctxt().kind(current) {
                let pointee = self.resolve_deep(pointee);
                if seen.contains(&pointee) {
                    self.report_field_cycle(base_ty, &steps, target, span);
                    return FieldChain::Failed;
                }
                seen.push(pointee);
                steps.push(DerefStep::Ref { kind });
                effective_exclusive &= kind.is_exclusive();
                writable = kind.is_exclusive();
                current = pointee;
            }

            match probe(self, current) {
                FieldProbe::Found(value) => return FieldChain::Found { value, steps },
                FieldProbe::Missing(ty) => candidate = Some(ty),
                FieldProbe::Skip => {}
                FieldProbe::Failed => return FieldChain::Failed,
            }

            if matches!(self.hir.ty_ctxt().kind(current), TyKind::Error) {
                return FieldChain::Failed;
            }
            if matches!(self.hir.ty_ctxt().kind(current), TyKind::RawPtr { .. }) {
                return FieldChain::Missing { candidate };
            }
            if steps.len() >= MAX_AUTODEREF_STEPS {
                self.report_field_limit(base_ty, &steps, target, span);
                return FieldChain::Failed;
            }
            match self.resolve_deref(current, effective_exclusive, span) {
                DerefResolution::Found(resolved) => {
                    // A missing member is reported by the caller; only a real
                    // `DerefMut` step needs a writable base place.
                    if effective_exclusive && !writable {
                        self.report_mutable_borrow(base_expr);
                        return FieldChain::Failed;
                    }
                    if seen.contains(&resolved.target) {
                        self.report_field_cycle(base_ty, &steps, target, span);
                        return FieldChain::Failed;
                    }
                    seen.push(resolved.target);
                    writable = resolved.kind.is_exclusive();
                    steps.push(DerefStep::Protocol(resolved.call));
                    current = resolved.target;
                }
                DerefResolution::Missing if effective_exclusive => {
                    if self.has_shared_deref(current) {
                        self.report_field_exclusive(target, current, span);
                        return FieldChain::Failed;
                    }
                    return FieldChain::Missing { candidate };
                }
                DerefResolution::Missing => return FieldChain::Missing { candidate },
                DerefResolution::Failed => return FieldChain::Failed,
            }
        }
    }

    /// Renders the types along a recorded chain for `E3132`.
    pub(super) fn deref_chain_text(&self, base_ty: TyId, steps: &[DerefStep]) -> String {
        let tcx = self.hir.ty_ctxt();
        let mut current = base_ty;
        let mut text = self.ty_text(current);
        for step in steps {
            let target = match step {
                DerefStep::Ref { .. } => tcx.ref_parts(current).map(|(_, pointee)| pointee),
                DerefStep::Protocol(call) => {
                    tcx.ref_parts(call.method.ret_ty).map(|(_, target)| target)
                }
            };
            let Some(target) = target else {
                break;
            };
            text.push_str(" -> ");
            text.push_str(&self.ty_text(target));
            current = target;
        }
        text
    }

    /// Reports a field chain that repeats a type.
    fn report_field_cycle(&self, base_ty: TyId, steps: &[DerefStep], target: &str, span: Span) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` does not terminate while looking for {target}",
                self.deref_chain_text(base_ty, steps)
            ),
        )
        .help(
            "make `Target` reach a different type, or dereference explicitly at the intended step",
        )
        .emit();
    }

    /// Reports a field chain longer than the step limit.
    fn report_field_limit(&self, base_ty: TyId, steps: &[DerefStep], target: &str, span: Span) {
        self.error(
            codes::E3132,
            span,
            format!(
                "the dereference chain `{}` exceeds {MAX_AUTODEREF_STEPS} steps while looking for {target}",
                self.deref_chain_text(base_ty, steps)
            ),
        )
        .help("make `Target` reach the final type in fewer steps, or dereference explicitly")
        .emit();
    }

    /// Reports a missing `DerefMut` step in an exclusive field chain.
    fn report_field_exclusive(&self, target: &str, ty: TyId, span: Span) {
        self.error(
            codes::E3133,
            span,
            format!(
                "cannot access {target} of `{}` exclusively because it does not implement `DerefMut`",
                self.ty_text(ty)
            ),
        )
        .help("implement `DerefMut` for the type, or use a shared read")
        .emit();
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
