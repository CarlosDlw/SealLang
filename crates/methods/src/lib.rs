//! The compiler-owned intrinsic method catalog.
//!
//! Seal methods are resolved statically. This crate is the single source of
//! truth for their names, owners, receiver modes, signatures, applicability
//! domains, and lowering operations; type checking, MIR, and code generation
//! all consume the same entries, so a method cannot mean different things in
//! different phases.
//!
//! The catalog is closed in v0.1: users cannot add methods to primitive types,
//! arrays, or slices. Methods on nominal structs arrive with `impl`, which
//! adds a separate user-method table without changing this lookup.

#![warn(missing_docs)]

mod catalog;
mod op;
mod signature;

pub use op::IntrinsicOp;
pub use signature::{
    Availability, MethodDef, MethodDomain, MethodOwner, ParamKind, PrimitiveShape, ReceiverMode,
    ReturnKind,
};

/// Panic message for a `str::char_at` index at or past the string length.
pub const STR_CHAR_AT_OUT_OF_BOUNDS: &str = "char_at index is out of bounds";

/// Panic message for a `str::char_at` index inside a multibyte scalar.
pub const STR_CHAR_AT_NOT_BOUNDARY: &str = "char_at index is not a char boundary";

/// Panic message for malformed bytes reached through an unchecked string.
pub const STR_INVALID_UTF8: &str = "string contains invalid UTF-8";

/// Panic message for a violated `as_ascii_unchecked` precondition.
pub const ASCII_UNCHECKED_PRECONDITION: &str = "as_ascii_unchecked requires a value <= 0x7F";

/// A stable catalog family. Family names and order are part of identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MethodFamily {
    /// Signed and unsigned integer methods.
    Integer,
    /// Fixed-width ASCII byte methods.
    Ascii,
    /// Floating-point methods.
    Float,
    /// Boolean and character methods.
    Scalar,
    /// Array and slice methods.
    Sequence,
    /// String methods.
    String,
    /// Raw pointer methods.
    Pointer,
}

impl MethodFamily {
    /// Every family in stable identifier order.
    pub const ALL: [Self; 7] = [
        Self::Integer,
        Self::Ascii,
        Self::Float,
        Self::Scalar,
        Self::Sequence,
        Self::String,
        Self::Pointer,
    ];

    /// Returns the family's catalog slice.
    const fn entries(self) -> &'static [MethodDef] {
        match self {
            Self::Integer => catalog::integer::ENTRIES,
            Self::Ascii => catalog::ascii::ENTRIES,
            Self::Float => catalog::float::ENTRIES,
            Self::Scalar => catalog::scalar::ENTRIES,
            Self::Sequence => catalog::sequence::ENTRIES,
            Self::String => catalog::string::ENTRIES,
            Self::Pointer => catalog::pointer::ENTRIES,
        }
    }
}

/// A stable identifier for one catalog entry: family plus family-local index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MethodId {
    family: MethodFamily,
    index: u16,
}

impl MethodId {
    /// Creates an identifier from a family and its index within that family.
    pub(crate) const fn new(family: MethodFamily, index: usize) -> Self {
        assert!(
            index < family.entries().len(),
            "method index is out of range"
        );
        Self {
            family,
            index: index as u16,
        }
    }

    /// Creates an identifier from its stable family and index.
    ///
    /// # Panics
    ///
    /// Panics if `index` does not name an entry in `family`. Catalog
    /// identifiers are an internal compiler value, never user input.
    pub fn from_parts(family: MethodFamily, index: usize) -> Self {
        Self::new(family, index)
    }

    /// Returns the stable family of this method.
    pub const fn family(self) -> MethodFamily {
        self.family
    }

    /// Returns the index within its family.
    pub const fn index(self) -> usize {
        self.index as usize
    }

    /// Returns the definition for this method.
    pub fn def(self) -> &'static MethodDef {
        &self.family.entries()[self.index()]
    }
}

/// Looks up a method by owner and name, ignoring width applicability.
///
/// Type checking and IDE lookups on a concrete receiver must use [`find_for`]
/// so a domain-restricted method is not offered on a disallowed width.
pub fn find(owner: MethodOwner, name: &str) -> Option<MethodId> {
    methods_of(owner).find_map(|(id, method)| (method.name == name).then_some(id))
}

/// Looks up a method that applies to a concrete receiver shape.
pub fn find_for(owner: MethodOwner, name: &str, shape: PrimitiveShape) -> Option<MethodId> {
    if shape.owner != owner {
        return None;
    }
    methods_of(owner)
        .find_map(|(id, method)| (method.name == name && method.applies(shape)).then_some(id))
}

/// Returns every method belonging to `owner`, in stable catalog order.
pub fn methods_of(owner: MethodOwner) -> impl Iterator<Item = (MethodId, &'static MethodDef)> {
    MethodFamily::ALL.into_iter().flat_map(move |family| {
        family
            .entries()
            .iter()
            .enumerate()
            .filter(move |(_, method)| method.owner == owner)
            .map(move |(index, method)| (MethodId::new(family, index), method))
    })
}

/// Returns whether `method` applies to `shape`.
pub const fn method_applies(method: &MethodDef, shape: PrimitiveShape) -> bool {
    method.applies(shape)
}

/// Iterates every catalog entry with its stable identifier.
pub fn methods() -> impl Iterator<Item = (MethodId, &'static MethodDef)> {
    MethodFamily::ALL.into_iter().flat_map(|family| {
        family
            .entries()
            .iter()
            .enumerate()
            .map(move |(index, method)| (MethodId::new(family, index), method))
    })
}

#[cfg(test)]
mod tests;
