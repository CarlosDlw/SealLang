//! Bounds that an associated type promises.
//!
//! A declaration such as `type Sink: Sink` constrains whatever an
//! implementation chooses. The declaration stores its bounds against
//! `<Self as Trait<..>>::Name`, because that is the only self type meaningful
//! before an implementation is selected. A use site writes `<F as Trait>::Name`,
//! so the trait's `Self` and arguments are replaced by the projection's own
//! before the bounds can answer anything.

use crate::const_arg::GenericArg;
use crate::ctxt::TyCtxt;
use crate::generics::{Bound, TraitRef};
use crate::id::TyId;

/// Returns the bounds `projection` promises, instantiated for its use site.
///
/// A projection of a trait with no matching declaration, or one whose
/// declaration carries no bounds, promises nothing and returns an empty list.
pub fn projection_bounds(ctxt: &TyCtxt, projection: TyId) -> Vec<Bound> {
    let Some((assoc, self_ty, args)) = ctxt.projection_parts(projection) else {
        return Vec::new();
    };
    let Some(generics) = ctxt.generics(assoc) else {
        return Vec::new();
    };
    let Some(trait_def) = generics.parent else {
        return Vec::new();
    };
    let Some(definition) = ctxt.trait_def(trait_def) else {
        return Vec::new();
    };
    let Some(declaration) = definition
        .assoc_types
        .iter()
        .find(|declaration| declaration.def == assoc)
    else {
        return Vec::new();
    };
    let mut arguments = Vec::with_capacity(1 + ctxt.substs_args(args).len());
    arguments.push(GenericArg::Type(self_ty));
    arguments.extend(ctxt.substs_args(args));
    let substs = ctxt.generic_substs(&arguments);
    declaration
        .bounds
        .iter()
        .map(|bound| match bound {
            Bound::Trait(trait_ref) => Bound::Trait(TraitRef::new(
                trait_ref.trait_def,
                ctxt.substitute(trait_ref.self_ty, substs),
                ctxt.generic_substs(
                    &ctxt
                        .substs_args(trait_ref.args)
                        .into_iter()
                        .map(|argument| ctxt.substitute_generic_arg(argument, substs))
                        .collect::<Vec<_>>(),
                ),
            )),
            other => *other,
        })
        .collect()
}
