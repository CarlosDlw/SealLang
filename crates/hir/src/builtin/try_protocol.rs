//! The compiler-provided `Try` and `FromResidual` protocol traits.
//!
//! `Try` describes how a carrier exposes failure, and `FromResidual` describes
//! how a residual converts into the destination carrier. Both traits are
//! installed before user items so ordinary trait lookup, coherence, and bounds
//! see them like any other declaration.

use seal_def::DefId;
use seal_symbol::Interner;
use seal_ty::TraitMethodReceiver;

use super::{build_method, create_trait, install_trait_definition, param_ty};
use crate::Hir;

/// The stable definition IDs of the `Try` and `FromResidual` traits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TryProtocolDefs {
    pub(crate) trait_def: DefId,
    pub(crate) branch: DefId,
    pub(crate) from_residual_trait: DefId,
    pub(crate) from_residual: DefId,
}

/// Installs `Try` and `FromResidual` into an HIR that already has
/// `ControlFlow`.
pub(crate) fn install(hir: &mut Hir, interner: &Interner) -> TryProtocolDefs {
    let (trait_def, generics) = create_trait(hir, interner, "Try", &["Output", "Residual"]);
    let output = param_ty(hir, trait_def, 1);
    let residual = param_ty(hir, trait_def, 2);
    let branch_return = hir.ty_ctxt().control_flow_ty(residual, output);
    let (branch, branch_def) = build_method(
        hir,
        interner,
        trait_def,
        "branch",
        Some(TraitMethodReceiver { reference: None }),
        Vec::new(),
        branch_return,
    );
    install_trait_definition(
        hir,
        interner,
        "Try",
        trait_def,
        generics,
        Vec::new(),
        vec![branch_def],
    );

    let (from_residual_trait, generics) =
        create_trait(hir, interner, "FromResidual", &["Residual"]);
    let residual = param_ty(hir, from_residual_trait, 1);
    let self_ty = param_ty(hir, from_residual_trait, 0);
    let (from_residual, from_residual_def) = build_method(
        hir,
        interner,
        from_residual_trait,
        "from_residual",
        None,
        vec![residual],
        self_ty,
    );
    install_trait_definition(
        hir,
        interner,
        "FromResidual",
        from_residual_trait,
        generics,
        Vec::new(),
        vec![from_residual_def],
    );

    hir.ty_ctxt().set_try_traits(trait_def, from_residual_trait);

    TryProtocolDefs {
        trait_def,
        branch,
        from_residual_trait,
        from_residual,
    }
}
