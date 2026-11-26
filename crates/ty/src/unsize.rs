//! Structural unsizing plans for sized-to-unsized coercions.
//!
//! A plan is the evidence that one type can be viewed through another's
//! metadata without changing its data pointer. The recursion follows the
//! trailing field of custom dynamically sized structs, so nested tails are
//! described by one structural path. Trait proof and vtable construction stay
//! outside this query; the plan only records which terminal step supplies the
//! metadata word.

use crate::ctxt::TyCtxt;
use crate::generics::TraitRef;
use crate::id::{AdtId, SubstsId, TyId};
use crate::kind::TyKind;

/// The terminal operation that produces an unsizing metadata word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsizeTerminal {
    /// An array is viewed as a slice of the same element type.
    ArrayToSlice {
        /// The source array's length.
        length: u64,
    },
    /// A concrete value is viewed as a trait object.
    ConcreteToDyn {
        /// The concrete implementing type.
        concrete: TyId,
        /// The trait object's erased trait reference.
        trait_ref: TraitRef,
    },
}

/// A structural path from a sized source to an unsized target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsizePlan {
    /// Field indices from the outermost aggregate to the terminal step.
    pub path: Vec<usize>,
    /// The step that supplies the final metadata word.
    pub terminal: UnsizeTerminal,
}

impl TyCtxt {
    /// Builds the structural unsizing plan from `source` to `target`.
    ///
    /// Returns `None` unless `source` is sized, `target` is unsized, and every
    /// aggregate on the path is the same definition with identical prefix
    /// fields. A plan alone does not prove a trait bound; a `ConcreteToDyn`
    /// terminal still needs the target's trait to hold.
    pub fn unsize_plan(&self, source: TyId, target: TyId) -> Option<UnsizePlan> {
        if source == target || !self.is_sized(source) || self.is_sized(target) {
            return None;
        }
        self.unsize_plan_inner(source, target, &mut Vec::new(), &mut Vec::new())
    }

    fn unsize_plan_inner(
        &self,
        source: TyId,
        target: TyId,
        path: &mut Vec<usize>,
        visiting: &mut Vec<(AdtId, SubstsId, AdtId, SubstsId)>,
    ) -> Option<UnsizePlan> {
        if source == target || !self.is_sized(source) || self.is_sized(target) {
            return None;
        }
        match (self.kind(source), self.kind(target)) {
            (
                TyKind::Array {
                    element: source_element,
                    length,
                },
                TyKind::Slice {
                    element: target_element,
                },
            ) if source_element == target_element => Some(UnsizePlan {
                path: path.clone(),
                terminal: UnsizeTerminal::ArrayToSlice { length },
            }),
            (
                _,
                TyKind::Dyn {
                    trait_def,
                    args: trait_args,
                    bindings,
                },
            ) => Some(UnsizePlan {
                path: path.clone(),
                terminal: UnsizeTerminal::ConcreteToDyn {
                    concrete: source,
                    // The object selects its associated types, so the proof the
                    // coercion still has to discharge carries the bindings.
                    trait_ref: TraitRef::new(trait_def, source, trait_args).with_bindings(bindings),
                },
            }),
            (
                TyKind::Adt {
                    adt: source_adt,
                    args: source_args,
                },
                TyKind::Adt {
                    adt: target_adt,
                    args: target_args,
                },
            ) if source_adt == target_adt => {
                let target_tail = self.unsized_tail(target_adt, target_args)?;
                let definition = self.adt(target_adt);
                let source_tail_field = definition.fields.get(target_tail.field_index)?;
                // A tail written as an associated type resolves to the definition
                // this instance chose, so the structural comparison sees the same
                // type the target's tail names.
                let source_tail = self.substitute(source_tail_field.ty, source_args);
                let source_tail = self.concrete_definition(source_tail).unwrap_or(source_tail);
                let prefix_matches =
                    definition.fields[..target_tail.field_index]
                        .iter()
                        .all(|field| {
                            self.substitute(field.ty, source_args)
                                == self.substitute(field.ty, target_args)
                        });
                if !prefix_matches {
                    return None;
                }
                let key = (source_adt, source_args, target_adt, target_args);
                if visiting.contains(&key) {
                    return None;
                }
                visiting.push(key);
                path.push(target_tail.field_index);
                let plan =
                    self.unsize_plan_inner(source_tail, target_tail.field_ty, path, visiting);
                path.pop();
                visiting.pop();
                plan
            }
            _ => None,
        }
    }
}
