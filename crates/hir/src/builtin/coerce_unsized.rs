//! The compiler-provided `CoerceUnsized` trait.
//!
//! `CoerceUnsized<Target>` is the opt-in authorization for an owning pointer
//! conversion. It is a marker: the trait declares no methods and no associated
//! types. Implementing it does not make every pair of instantiations coercible;
//! type checking still derives the structural plan and proves each nested
//! wrapper before it records a conversion.
//!
//! The name is reserved so a source declaration cannot replace the compiler's
//! trait. `Box`, `NonNull`, and other owning pointers opt in by implementing it;
//! the compiler never recognizes those names.

use seal_def::DefId;
use seal_symbol::Interner;

use super::{create_trait, install_trait_definition};
use crate::Hir;

/// The stable definition IDs of the compiler-provided `CoerceUnsized` trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoerceUnsizedDefs {
    /// The `CoerceUnsized` trait declaration.
    pub(crate) trait_def: DefId,
}

/// Installs `CoerceUnsized<Target>` into an empty HIR.
///
/// The trait has its implicit `Self`, one declared `Target` parameter, and no
/// methods or associated types.
pub(crate) fn install(hir: &mut Hir, interner: &Interner) -> CoerceUnsizedDefs {
    let (trait_def, generics) = create_trait(hir, interner, "CoerceUnsized", &["Target"]);
    install_trait_definition(
        hir,
        interner,
        "CoerceUnsized",
        trait_def,
        generics,
        Vec::new(),
        Vec::new(),
    );
    CoerceUnsizedDefs { trait_def }
}
