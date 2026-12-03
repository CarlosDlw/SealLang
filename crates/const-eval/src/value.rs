//! Typed constant values, now owned by [`seal_interp`].
//!
//! The VM runs the same values, so the definitions moved to the shared core and
//! this module keeps every name constant evaluation already used. A value is
//! still a typed tree with allocation provenance; nothing about it is specific to
//! constant evaluation.

pub use seal_interp::{
    AllocId, AllocSource, Allocations, ConstAllocation, ConstPointer, ConstValue, Dependency,
    DependencyKind, StaticData, TraitObjectKey,
};
