//! Entry-return resolution.
//!
//! An entry point turns its return value into the process exit status. Two
//! forms need no trait: `()` exits with `0` and `i32` exits with the returned
//! integer. Every other form is accepted only when exactly one concrete impl
//! of the compiler-provided `EntryReturn` protocol applies, and the query
//! records that impl's `into_exit_code` instance for monomorphization and code
//! generation.
//!
//! The query is deliberately independent of body checking: it reads the
//! checked signature, proves one trait goal, and builds the same protocol call
//! that an indexed or dereferenced expression would record. A failed proof is
//! reported once, at the entry definition, and the program never reaches
//! monomorphization.

use seal_def::{DefId, DefKind};
use seal_diagnostics::DiagCtxt;
use seal_error_codes as codes;
use seal_hir::{Hir, Protocol};
use seal_symbol::Interner;
use seal_ty::{IntTy, TraitRef, TyKind};

use super::Checker;
use super::protocol::CandidateTarget;
use super::trait_solver::Proof;
use crate::results::{EntryReturn, ReceiverAdjust, TypeckResults};

/// Resolves the exit-status contract of the entry point `definition`.
///
/// Returns [`EntryReturn::Unit`] or [`EntryReturn::I32`] for the two forms that
/// need no trait, and [`EntryReturn::Convert`] for a type with exactly one
/// applicable `EntryReturn` implementation.
///
/// Returns `None` in two cases. A return type that already produced a
/// diagnostic is skipped, because a second error would only repeat the first.
/// A return type with no usable conversion is reported as `E6001` at the
/// definition, and the entry point is rejected.
///
/// The caller must pass the merged [`TypeckResults`] of a fully checked file;
/// the query never checks a body and never re-infers a type.
pub(crate) fn check_entry_return(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    results: &TypeckResults,
    definition: DefId,
) -> Option<EntryReturn> {
    Checker::for_body(hir, dcx, interner, pointer_width, results).resolve_entry_return(definition)
}

impl Checker<'_> {
    /// Resolves the exit-status contract for one entry definition.
    fn resolve_entry_return(&mut self, definition: DefId) -> Option<EntryReturn> {
        if self.hir.definitions().kind(definition) != DefKind::Function {
            return None;
        }
        let Some(signature) = self.signature(definition).cloned() else {
            self.dcx.bug(format!(
                "the entry definition {definition:?} has no checked signature"
            ));
        };
        self.owner = Some(definition);
        self.env = self.hir.param_env(definition);
        self.ret = signature.ret;

        let return_ty = self.normalize_deep(signature.ret);
        // An already-errored type, an inference variable, and an unresolved
        // projection all stand for an earlier diagnostic. Reporting a missing
        // conversion on top of it would only repeat the same cause.
        if self.is_error(return_ty)
            || self.contains_infer(return_ty)
            || matches!(
                self.hir.ty_ctxt().kind(return_ty),
                TyKind::Projection { .. }
            )
        {
            return None;
        }
        match self.hir.ty_ctxt().kind(return_ty) {
            TyKind::Unit => return Some(EntryReturn::Unit),
            TyKind::Int(IntTy::I32) => return Some(EntryReturn::I32),
            _ => {}
        }

        let trait_def = self.hir.protocol_trait(Protocol::EntryReturn);
        let method_def = self.hir.protocol_defs().into_exit_code();
        let method_name = self.hir.definitions().name(method_def);
        let goal = TraitRef::new(trait_def, return_ty, self.hir.ty_ctxt().empty_substs());
        let proof = self.prove_trait(goal);
        if proof != Proof::Proven {
            self.report_invalid_entry_return(definition, return_ty, proof);
            return None;
        }

        let mut candidates = self.protocol_candidates(return_ty, trait_def, method_name, false);
        if candidates.len() != 1 {
            self.dcx.bug(format!(
                "`{return_ty:?}` proved `EntryReturn` but has {} candidates",
                candidates.len()
            ));
        }
        let candidate = candidates
            .pop()
            .expect("exactly one candidate was required above");
        if !matches!(candidate.target, CandidateTarget::Impl { .. }) {
            // A bound or dynamic candidate cannot be called by the entry
            // wrapper, which has no receiver expression and no vtable.
            self.report_invalid_entry_return(definition, return_ty, Proof::Missing);
            return None;
        }

        let span = self.hir.definitions().get(definition).span;
        let call = self.build_protocol_call(&candidate, return_ty, span)?;
        let Some(instance) = call.instance else {
            self.dcx.bug(format!(
                "the `EntryReturn` implementation for `{return_ty:?}` has no instance"
            ));
        };
        if call.method.receiver_adjust != ReceiverAdjust::None {
            self.dcx.bug(format!(
                "the `EntryReturn` implementation for `{return_ty:?}` does not take `self` by value"
            ));
        }
        if !matches!(
            self.hir.ty_ctxt().kind(call.method.ret_ty),
            TyKind::Int(IntTy::I32)
        ) {
            self.dcx.bug(format!(
                "the `EntryReturn` implementation for `{return_ty:?}` does not return `i32`"
            ));
        }
        Some(EntryReturn::Convert(instance))
    }

    /// Reports an entry return type that has no usable conversion.
    ///
    /// The primary span is the whole definition, so the diagnostic points at
    /// the declaration a reader must change. The help depends on why the
    /// conversion is unavailable and on whether `ty` is a local nominal type
    /// that could implement the protocol.
    fn report_invalid_entry_return(&self, definition: DefId, ty: seal_ty::TyId, proof: Proof) {
        let found = self.ty_text(ty);
        let local = self.is_local_nominal(ty, definition);
        let label = if local {
            format!("`{found}` does not implement `EntryReturn`")
        } else {
            format!("this entry point returns `{found}`")
        };
        let help = match proof {
            Proof::Ambiguous => "the implementation is ambiguous; remove the overlapping impl",
            Proof::Recursive => "the implementation depends on itself",
            Proof::Missing | Proof::Proven if local => {
                "implement `EntryReturn` for this type, or return `i32`, `()`, or `Result<T, E>`"
            }
            Proof::Missing | Proof::Proven => {
                "return `i32`, `()`, or `Result<T, E>`, or use a local type that implements `EntryReturn`"
            }
        };
        self.dcx
            .error("invalid entry point")
            .code(codes::E6001.diag_code())
            .primary(self.hir.definitions().get(definition).span, label)
            .help(help)
            .emit();
    }

    /// Returns whether `ty` is a nominal type declared by the entry's package.
    ///
    /// Only such a type can gain an implementation from the program being
    /// compiled; a primitive or foreign type cannot, so its help names the
    /// accepted forms instead of suggesting an impl the program could not
    /// write.
    fn is_local_nominal(&self, ty: seal_ty::TyId, definition: DefId) -> bool {
        let ty_ctxt = self.hir.ty_ctxt();
        let TyKind::Adt { adt, .. } = ty_ctxt.kind(ty) else {
            return false;
        };
        let declared = ty_ctxt.adt(adt).def;
        self.hir.definitions().package(declared) == self.hir.definitions().package(definition)
    }
}
