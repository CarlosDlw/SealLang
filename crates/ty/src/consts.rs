//! The identity of a constant read until its value is evaluated.
//!
//! A module-scope constant names its definition directly. An associated
//! constant does not: a trait may declare it once and every implementation may
//! write a different value, so a read only names the declaration and the trait
//! reference that selects the implementation. The reference is what type
//! checking records and what monomorphization substitutes, and the value exists
//! only after that substitution names one definition.

use seal_def::DefId;

use crate::{SubstsId, TraitDef, TraitRef, TyCtxt};

/// A constant read, identified well enough to produce its value.
///
/// A reference is `Copy` and carries no value: evaluation happens once, after
/// monomorphization has replaced every projection with the definition the
/// implementation wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConstRef {
    /// The constant whose value this read produces.
    ///
    /// Used for a module-scope constant and for an associated constant of a
    /// concrete implementation, where the definition is already known.
    Def {
        /// The definition whose initializer is evaluated.
        def: DefId,
        /// The type arguments of the definition's owner.
        substs: SubstsId,
    },
    /// The declaration and the trait reference that select its definition.
    ///
    /// Used for a trait constant whose implementation is not selected yet: the
    /// self type may be a type parameter, and even a concrete type only names
    /// the implementation once a trait reference is proven.
    Projection {
        /// The trait's declaration of the constant.
        constant: DefId,
        /// The trait applied to the self type, with its own arguments.
        trait_ref: TraitRef,
    },
}

impl ConstRef {
    /// Returns the constant this reference selects.
    ///
    /// A definition reference selects itself; a projection selects the
    /// declaration, which is the only definition that exists before an
    /// implementation is chosen.
    pub fn constant(&self) -> DefId {
        match self {
            Self::Def { def, .. } => *def,
            Self::Projection { constant, .. } => *constant,
        }
    }
}

/// Maps a declaration's parameters to what a trait reference supplies.
///
/// An associated constant of a trait is declared over `Self` followed by the
/// trait's own parameters, and a trait reference supplies exactly that list: the
/// self type first, then the trait's arguments. A parameter the reference does
/// not supply keeps its own parameter type, which is the template form a
/// partially applied reference still stands for.
pub fn trait_ref_substs(tcx: &TyCtxt, declaration: &TraitDef, trait_ref: TraitRef) -> SubstsId {
    let mut arguments = vec![crate::GenericArg::Type(trait_ref.self_ty)];
    arguments.extend(tcx.substs_args(trait_ref.args));
    let substituted: Vec<crate::GenericArg> = declaration
        .generics
        .params
        .iter()
        .enumerate()
        .map(|(index, parameter)| {
            arguments
                .get(index)
                .copied()
                .unwrap_or_else(|| match parameter.kind {
                    crate::GenericParamKind::Type(param) => {
                        crate::GenericArg::Type(tcx.param_ty(param))
                    }
                    crate::GenericParamKind::Const { param, .. } => {
                        crate::GenericArg::Const(crate::ConstArg::Param(param))
                    }
                })
        })
        .collect();
    tcx.generic_substs(&substituted)
}

/// Rewrites the type arguments of a constant reference.
///
/// A definition reference keeps its definition and takes the instantiation's
/// arguments. A projection keeps its declaration and gains the trait reference
/// the substitution produced: substituting a declaration never selects an
/// implementation, so the projection stays symbolic.
pub fn substitute_const_ref(tcx: &TyCtxt, substs: SubstsId, reference: ConstRef) -> ConstRef {
    match reference {
        ConstRef::Def { def, substs: own } => ConstRef::Def {
            def,
            substs: substitute_substs(tcx, substs, own),
        },
        ConstRef::Projection {
            constant,
            trait_ref,
        } => ConstRef::Projection {
            constant,
            trait_ref: substitute_trait_ref(tcx, substs, trait_ref),
        },
    }
}

fn substitute_substs(tcx: &TyCtxt, substs: SubstsId, own: SubstsId) -> SubstsId {
    if tcx.substs_args(substs).is_empty() {
        return own;
    }
    let substituted: Vec<_> = tcx
        .substs_args(own)
        .into_iter()
        .map(|argument| tcx.substitute_generic_arg(argument, substs))
        .collect();
    tcx.generic_substs(&substituted)
}

fn substitute_trait_ref(tcx: &TyCtxt, substs: SubstsId, trait_ref: TraitRef) -> TraitRef {
    if tcx.substs_args(substs).is_empty() {
        return trait_ref;
    }
    let self_ty = tcx.substitute(trait_ref.self_ty, substs);
    let args: Vec<_> = tcx
        .substs_args(trait_ref.args)
        .into_iter()
        .map(|argument| tcx.substitute_generic_arg(argument, substs))
        .collect();
    TraitRef::new(trait_ref.trait_def, self_ty, tcx.generic_substs(&args))
}

#[cfg(test)]
mod tests;
