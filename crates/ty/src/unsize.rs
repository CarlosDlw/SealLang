//! Structural unsizing plans for sized-to-unsized coercions.
//!
//! A plan is the evidence that one type can be viewed through another's
//! metadata without changing its data pointer. The recursion follows the
//! trailing field of custom dynamically sized structs, so nested tails are
//! described by one structural path. Trait proof and vtable construction stay
//! outside this query; the plan only records which terminal step supplies the
//! metadata word.

use crate::const_arg::ConstArg;
use crate::ctxt::TyCtxt;
use crate::generics::TraitRef;
use crate::id::{AdtId, SubstsId, TyId};
use crate::kind::{RawPtrKind, RefKind, TyKind};

/// The maximum number of wrapper fields one owning unsizing plan may traverse.
pub const MAX_COERCE_UNSIZE_DEPTH: usize = 16;

/// Why an owning unsizing plan could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoerceUnsizeError {
    /// The pair does not satisfy the owning-wrapper shape or has no terminal.
    Incompatible,
    /// A wrapper instantiation pair repeats on the changed-field path.
    Cycle,
    /// The changed-field path exceeds [`MAX_COERCE_UNSIZE_DEPTH`].
    Depth,
}

/// The terminal operation that produces an unsizing metadata word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsizeTerminal {
    /// An array is viewed as a slice of the same element type.
    ArrayToSlice {
        /// The source array's length as a type-level constant.
        length: ConstArg,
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
                    ..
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
                    ..
                },
                TyKind::Adt {
                    adt: target_adt,
                    args: target_args,
                    ..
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

    /// Builds the structural owning plan from a sized wrapper `source` to a
    /// sized wrapper `target`.
    ///
    /// The pair must instantiate the same struct, both sides must be sized, and
    /// exactly one field may differ after substitution. The changed field is
    /// either a pointer pair that delegates to [`TyCtxt::unsize_plan`] or a
    /// nested wrapper pair that recurses. Every sibling field must be equal.
    ///
    /// The returned path names the changed field at every wrapper level and then
    /// the existing pointer-pointee plan's path, so a two-level wrapper such as
    /// `Owner<T>` containing `Ptr<T>` produces `[0, 0]`.
    pub fn coerce_unsized_plan(
        &self,
        source: TyId,
        target: TyId,
    ) -> Result<UnsizePlan, CoerceUnsizeError> {
        if source == target
            || !self.is_sized(source)
            || !self.is_sized(target)
            || !matches!(self.kind(source), TyKind::Adt { .. })
            || !matches!(self.kind(target), TyKind::Adt { .. })
        {
            return Err(CoerceUnsizeError::Incompatible);
        }
        self.coerce_unsized_plan_inner(source, target, &mut Vec::new(), &mut Vec::new())
    }

    fn coerce_unsized_plan_inner(
        &self,
        source: TyId,
        target: TyId,
        path: &mut Vec<usize>,
        visiting: &mut Vec<(AdtId, SubstsId, AdtId, SubstsId)>,
    ) -> Result<UnsizePlan, CoerceUnsizeError> {
        // The public entry point already proved both sides sized. Every nested
        // wrapper is a field of a sized aggregate, so it is sized as well. The
        // recursive step only has to reject equal types and detect cycles.
        if source == target {
            return Err(CoerceUnsizeError::Incompatible);
        }
        let (
            TyKind::Adt {
                adt: source_adt,
                args: source_args,
                ..
            },
            TyKind::Adt {
                adt: target_adt,
                args: target_args,
                ..
            },
        ) = (self.kind(source), self.kind(target))
        else {
            return Err(CoerceUnsizeError::Incompatible);
        };
        if source_adt != target_adt || !self.adt(source_adt).is_struct() {
            return Err(CoerceUnsizeError::Incompatible);
        }
        let definition = self.adt(source_adt);
        let key = (source_adt, source_args, target_adt, target_args);
        if visiting.contains(&key) {
            return Err(CoerceUnsizeError::Cycle);
        }

        let mut changed: Option<(usize, TyId, TyId)> = None;
        for (index, field) in definition.fields.iter().enumerate() {
            let source_field = self.field_type_after_substitution(field.ty, source_args);
            let target_field = self.field_type_after_substitution(field.ty, target_args);
            if source_field == target_field {
                continue;
            }
            if changed.is_some() {
                return Err(CoerceUnsizeError::Incompatible);
            }
            changed = Some((index, source_field, target_field));
        }
        let Some((index, source_field, target_field)) = changed else {
            return Err(CoerceUnsizeError::Incompatible);
        };

        if let (Some((source_kind, source_pointee)), Some((target_kind, target_pointee))) = (
            pointer_parts(self, source_field),
            pointer_parts(self, target_field),
        ) {
            if source_kind != target_kind {
                return Err(CoerceUnsizeError::Incompatible);
            }
            let source_pointee = self
                .concrete_definition(source_pointee)
                .unwrap_or(source_pointee);
            let target_pointee = self
                .concrete_definition(target_pointee)
                .unwrap_or(target_pointee);
            let pointer_plan = self
                .unsize_plan(source_pointee, target_pointee)
                .ok_or(CoerceUnsizeError::Incompatible)?;
            let mut full_path = path.clone();
            full_path.push(index);
            full_path.extend(pointer_plan.path);
            return Ok(UnsizePlan {
                path: full_path,
                terminal: pointer_plan.terminal,
            });
        }

        let (TyKind::Adt { .. }, TyKind::Adt { .. }) =
            (self.kind(source_field), self.kind(target_field))
        else {
            return Err(CoerceUnsizeError::Incompatible);
        };
        if path.len() >= MAX_COERCE_UNSIZE_DEPTH {
            return Err(CoerceUnsizeError::Depth);
        }
        visiting.push(key);
        path.push(index);
        let plan = self.coerce_unsized_plan_inner(source_field, target_field, path, visiting);
        path.pop();
        visiting.pop();
        plan
    }

    fn field_type_after_substitution(&self, declared: TyId, args: SubstsId) -> TyId {
        let substituted = self.substitute(declared, args);
        self.concrete_definition(substituted).unwrap_or(substituted)
    }
}

/// The pointer family and mutability shared by an owning pointer field pair.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerShape {
    Ref(RefKind),
    Raw(RawPtrKind),
}

/// Returns a pointer's shape and its pointee.
fn pointer_parts(tcx: &TyCtxt, ty: TyId) -> Option<(PointerShape, TyId)> {
    match tcx.kind(ty) {
        TyKind::Ref { kind, pointee, .. } => Some((PointerShape::Ref(kind), pointee)),
        TyKind::RawPtr { kind, pointee } => Some((PointerShape::Raw(kind), pointee)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
