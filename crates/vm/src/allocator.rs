//! The closed table of foreign symbols the VM provides.
//!
//! The standard library allocates through four `extern "c"` declarations:
//! `seal_alloc`, `seal_alloc_zeroed`, `seal_realloc`, and `seal_dealloc`. Those
//! four are the whole ABI this interpreter implements. A declaration naming any
//! other symbol is `E2308` at its declaration, so a macro cannot reach the host
//! by inventing a symbol the language never promised.
//!
//! The arities are the declarations in `stdlib/std/src/alloc/ffi.sl`; a call with
//! a different argument count is a front-end error, not something this table
//! repairs.

/// One allocator symbol the VM implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AllocatorSymbol {
    /// `seal_alloc(size, align)`.
    Alloc,
    /// `seal_alloc_zeroed(size, align)`.
    AllocZeroed,
    /// `seal_realloc(pointer, old_size, align, new_size)`.
    Realloc,
    /// `seal_dealloc(pointer, size, align)`.
    Dealloc,
}

impl AllocatorSymbol {
    /// Every symbol the VM provides, in declaration order.
    pub const ALL: [Self; 4] = [Self::Alloc, Self::AllocZeroed, Self::Realloc, Self::Dealloc];

    /// Returns the symbol `name` names, or `None` when the VM provides none.
    ///
    /// A caller that gets `None` reports `E2308` with the name it was given; the
    /// name is the declaration's, so the diagnostic points at the declaration.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|symbol| symbol.name() == name)
    }

    /// Returns the linker symbol.
    pub fn name(self) -> &'static str {
        match self {
            Self::Alloc => "seal_alloc",
            Self::AllocZeroed => "seal_alloc_zeroed",
            Self::Realloc => "seal_realloc",
            Self::Dealloc => "seal_dealloc",
        }
    }

    /// Returns how many arguments the declaration takes.
    pub fn arity(self) -> usize {
        match self {
            Self::Alloc | Self::AllocZeroed => 2,
            Self::Realloc => 4,
            Self::Dealloc => 3,
        }
    }
}
