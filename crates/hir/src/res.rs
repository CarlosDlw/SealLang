//! The result of resolving a name.

use seal_def::DefId;
use seal_ty::{ConstParamId, TraitRef, TyId};

/// What a name resolved to.
///
/// Lowering never keeps a textual name for a resolved reference: consumers ask
/// the definition table for the details, which is what makes shadowing and
/// later renames irrelevant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Res {
    /// A function item.
    Function(DefId),
    /// An associated function reached through a qualified type whose
    /// implementation is generic over `Self`.
    ///
    /// The stored type is the qualifier before `::`. A blanket implementation
    /// (`impl<T> Trait for T`) cannot supply the implementation's parameters
    /// from its own header, so callers match the self parameter against this
    /// type before instantiating the function.
    AssociatedFunction {
        /// The implementation function.
        function: DefId,
        /// The type written before `::`.
        self_ty: TyId,
    },
    /// An associated trait function whose implementation is selected later.
    ///
    /// A default associated function has no impl function of its own. The
    /// stored trait reference gives type checking the concrete `Self` and trait
    /// arguments needed to instantiate the declaration.
    TraitFunction {
        /// The trait function declaration.
        function: DefId,
        /// The trait reference it is called through.
        trait_ref: TraitRef,
    },
    /// An associated trait function whose trait implementation is inferred from
    /// the call arguments and result type.
    ///
    /// Several implementations of the same trait can apply to one primitive
    /// self type with different trait arguments, as `From<u8>` and `From<i16>`
    /// do for `i32`. The qualifier fixes `Self` but not the trait arguments, so
    /// type checking instantiates the trait parameters as inference variables and
    /// lets the arguments and the expected type choose the implementation.
    InferredTraitFunction {
        /// The trait function declaration.
        function: DefId,
        /// The concrete type written before `::`.
        self_ty: TyId,
    },
    /// A constant item or block-scope constant declaration.
    Const(DefId),
    /// A const generic parameter read as a value.
    ConstParam {
        /// The const parameter identity.
        param: ConstParamId,
        /// The parameter's declaration.
        def: DefId,
        /// The declared scalar type of the value.
        ty: TyId,
    },
    /// An associated constant whose value is selected later.
    ///
    /// The stored constant is the trait declaration when the value comes from a
    /// trait, and the definition written in an implementation when the value is
    /// concrete. A required declaration has no value of its own: the read is
    /// only complete once an implementation is selected, which is why the
    /// resolution keeps the qualifier type and the trait reference instead of
    /// answering with a value.
    AssocConst {
        /// The trait declaration or implementation definition of the constant.
        constant: DefId,
        /// The type written before `::`.
        self_ty: seal_ty::TyId,
        /// The trait the constant belongs to, `None` for an inherent constant.
        trait_ref: Option<TraitRef>,
    },
    /// A static item or block-scope static declaration.
    Static(DefId),
    /// An enum variant used as a value.
    Variant {
        /// The enum definition.
        adt: DefId,
        /// The variant's index in its enum.
        variant: seal_ty::VariantIdx,
        /// The variant definition.
        def: DefId,
    },
    /// A parameter or `let` binding.
    Local(DefId),
    /// A value the enclosing closure captures.
    ///
    /// The index selects the environment slot; the closure definition owns the
    /// synthetic field and binding, and the origin of the captured value.
    Capture {
        /// The closure whose environment stores the value.
        closure: DefId,
        /// The environment slot.
        index: u32,
    },
}

impl Res {
    /// Returns the definition this resolution refers to.
    ///
    /// A capture reports its closure, because the environment slot is the
    /// closure's, not a standalone definition. Use the closure definition for
    /// the capture's field and binding.
    #[inline]
    pub const fn def(self) -> DefId {
        match self {
            Self::Function(def)
            | Self::AssociatedFunction { function: def, .. }
            | Self::Const(def)
            | Self::ConstParam { def, .. }
            | Self::AssocConst { constant: def, .. }
            | Self::Static(def)
            | Self::Variant { def, .. }
            | Self::Local(def) => def,
            Self::TraitFunction { function, .. } | Self::InferredTraitFunction { function, .. } => {
                function
            }
            Self::Capture { closure, .. } => closure,
        }
    }
}
