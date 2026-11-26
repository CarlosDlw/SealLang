//! Pointer metadata classification.
//!
//! A pointer's representation is determined by the pointee's metadata, not by
//! whether the pointee is sized. `str` and slices carry a length, trait objects
//! carry a vtable, and opaque types are unsized but have thin pointers.
//!
//! A pointer to a relaxed generic parameter or to a relaxed associated type has
//! no fixed metadata before monomorphization. [`PointerMetadata::Dependent`]
//! records that fact so layout and code generation never guess a thin or fat
//! representation.

use crate::id::TyId;

/// The metadata word a pointer to a pointee carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerMetadata {
    /// No metadata; the pointer is one word.
    Thin,
    /// A length word; the pointer is two words.
    Length,
    /// A vtable pointer; the pointer is two words.
    Vtable,
    /// The pointee is a relaxed parameter or a relaxed associated type, so the
    /// metadata depends on its concrete argument.
    Dependent(TyId),
    /// The pointee is unresolved, so its metadata is not known yet.
    Unknown,
}
