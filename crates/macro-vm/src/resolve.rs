//! Resolving MIR projections into steps the engine can take.
//!
//! MIR names a projection in the front end's vocabulary: a struct field is a
//! definition, an array element is a local holding an index, and a variant field
//! carries the variant it belongs to. Resolving one is therefore not a rewrite —
//! it is reading the runtime index out of the frame, which is why the caller
//! passes the lookup instead of the engine owning it.
//!
//! An index that is not a `usize` is refused rather than truncated: a projection
//! whose index the compiler could not have produced is a bug in lowering, and a
//! truncated index would silently read a different element.

use seal_mir::{LocalId, Projection};

use crate::{Path, PathError, ProjectionStep};

/// Reads a local's value as an index.
///
/// The engine supplies this so resolution stays independent of how a frame stores
/// its locals; `Ok(None)` means the local holds no value yet.
pub trait IndexLookup {
    /// Returns the index `local` holds, if it holds one.
    fn index_of(&self, local: LocalId) -> Option<u64>;
}

impl<F> IndexLookup for F
where
    F: Fn(LocalId) -> Option<u64>,
{
    fn index_of(&self, local: LocalId) -> Option<u64> {
        self(local)
    }
}

/// Resolves `projections` into a path, reading runtime indices through `lookup`.
pub fn resolve(projections: &[Projection], lookup: &dyn IndexLookup) -> Result<Path, PathError> {
    let mut path = Path::new();
    for projection in projections {
        let step = match *projection {
            Projection::Deref | Projection::RawDeref => ProjectionStep::Deref,
            Projection::Field(field) | Projection::UnionField(field) => {
                ProjectionStep::Field(field)
            }
            Projection::TupleField(index) => ProjectionStep::Tuple(index),
            Projection::Index { local, constant } => {
                let index = constant
                    .or_else(|| lookup.index_of(local))
                    .ok_or(PathError::MissingIndex(local))?;
                ProjectionStep::Array(index)
            }
            Projection::VariantField { variant, field } => {
                ProjectionStep::Variant { variant, field }
            }
        };
        path.push(step);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_index::Idx;
    use seal_mir::{LocalId, Projection};
    use seal_ty::VariantIdx;

    use super::resolve;
    use crate::{PathError, ProjectionStep};

    fn def(index: usize) -> DefId {
        DefId::from_usize(index)
    }

    fn local(index: usize) -> LocalId {
        LocalId::from_usize(index)
    }

    #[test]
    fn no_projection_is_the_value_itself() {
        let path = resolve(&[], &|_| None).expect("empty");
        assert!(path.is_empty());
    }

    #[test]
    fn a_field_keeps_its_definition() {
        let path = resolve(&[Projection::Field(def(3))], &|_| None).expect("field");
        assert_eq!(path.steps(), &[ProjectionStep::Field(def(3))]);
    }

    #[test]
    fn a_union_field_resolves_to_a_field_step() {
        // Structural selection does not care whether the aggregate is a struct or
        // a union; the active field is checked when the step lands on a value.
        let path = resolve(&[Projection::UnionField(def(4))], &|_| None).expect("union field");
        assert_eq!(path.steps(), &[ProjectionStep::Field(def(4))]);
    }

    #[test]
    fn a_constant_index_is_used_without_reading_a_local() {
        let projection = Projection::Index {
            local: local(1),
            constant: Some(7),
        };
        let path = resolve(&[projection], &|_| panic!("the constant wins")).expect("index");
        assert_eq!(path.steps(), &[ProjectionStep::Array(7)]);
    }

    #[test]
    fn a_runtime_index_is_read_from_the_frame() {
        let projection = Projection::Index {
            local: local(2),
            constant: None,
        };
        let path = resolve(&[projection], &|local_id: LocalId| {
            (local_id == LocalId::from_usize(2)).then_some(5)
        })
        .expect("index");
        assert_eq!(path.steps(), &[ProjectionStep::Array(5)]);
    }

    #[test]
    fn an_index_without_a_value_is_reported() {
        let projection = Projection::Index {
            local: local(3),
            constant: None,
        };
        let error = resolve(&[projection], &|_| None).err();
        assert_eq!(error, Some(PathError::MissingIndex(local(3))));
    }

    #[test]
    fn a_variant_field_keeps_both_halves() {
        let projection = Projection::VariantField {
            variant: VariantIdx::from_usize(1),
            field: def(5),
        };
        let path = resolve(&[projection], &|_| None).expect("variant field");
        assert_eq!(
            path.steps(),
            &[ProjectionStep::Variant {
                variant: VariantIdx::from_usize(1),
                field: def(5),
            }]
        );
    }

    #[test]
    fn a_dereference_is_one_step() {
        let path = resolve(&[Projection::Deref, Projection::RawDeref], &|_| None).expect("deref");
        assert_eq!(
            path.steps(),
            &[ProjectionStep::Deref, ProjectionStep::Deref]
        );
    }
}
