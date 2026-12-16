//! The compiler-provided `ControlFlow` enum.
//!
//! `ControlFlow<B, C>` is the result type of `Try::branch`. Its variants are
//! the two outcomes of a propagation: `Break` carries the residual and
//! `Continue` carries the successful output. The enum is installed before user
//! items so path resolution and type checking use the same declaration.

use seal_def::{DefData, DefId, DefKind};
use seal_index::Idx;
use seal_span::Span;
use seal_symbol::Interner;
use seal_ty::{AdtId, AdtKind, FieldDef, Generics, VariantDef, VariantIdx};

use super::{define_param, public};
use crate::Hir;

/// One variant of the compiler-provided `ControlFlow` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlFlowVariant {
    /// `ControlFlow::Break`: propagation stops with a residual.
    Break,
    /// `ControlFlow::Continue`: propagation continues with an output.
    Continue,
}

impl ControlFlowVariant {
    /// Every variant, in declaration order.
    pub const ALL: [Self; 2] = [Self::Break, Self::Continue];

    /// Returns the source-level variant name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Break => "Break",
            Self::Continue => "Continue",
        }
    }
}

/// The stable definition IDs of the compiler-provided `ControlFlow` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlFlowDefs {
    enum_def: DefId,
    adt: AdtId,
    break_variant: DefId,
    continue_variant: DefId,
    break_field: DefId,
    continue_field: DefId,
}

impl ControlFlowDefs {
    /// Returns the enum declaration.
    pub fn enum_def(self) -> DefId {
        self.enum_def
    }

    /// Returns the reserved aggregate for the enum.
    pub fn adt(self) -> AdtId {
        self.adt
    }

    /// Returns the variant declaration for `variant`.
    pub fn variant(self, variant: ControlFlowVariant) -> DefId {
        match variant {
            ControlFlowVariant::Break => self.break_variant,
            ControlFlowVariant::Continue => self.continue_variant,
        }
    }

    /// Returns the positional field declared by `variant`.
    pub fn field(self, variant: ControlFlowVariant) -> DefId {
        match variant {
            ControlFlowVariant::Break => self.break_field,
            ControlFlowVariant::Continue => self.continue_field,
        }
    }
}

/// Installs `ControlFlow` into an empty HIR.
pub(crate) fn install(hir: &mut Hir, interner: &Interner) -> ControlFlowDefs {
    let name = interner.intern("ControlFlow");
    let enum_def = hir.define(public(DefData::new(
        DefKind::Enum,
        name,
        Span::default(),
        Span::default(),
        None,
        false,
    )));
    let adt = hir.ty_ctxt().push_adt(enum_def, name, AdtKind::Enum);
    hir.insert_adt(enum_def, adt);

    let params = ["B", "C"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| define_param(hir, enum_def, interner.intern(name), index as u32))
        .collect();
    let generics = Generics::new(enum_def, None, params);
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    hir.ty_ctxt().set_generic_count(adt, 2);

    let break_ty = hir.ty_ctxt().param_ty(
        generics.params[0]
            .ty_param()
            .expect("B is a type parameter"),
    );
    let continue_ty = hir.ty_ctxt().param_ty(
        generics.params[1]
            .ty_param()
            .expect("C is a type parameter"),
    );

    let (break_variant, break_field) =
        define_variant(hir, interner, enum_def, ControlFlowVariant::Break);
    let (continue_variant, continue_field) =
        define_variant(hir, interner, enum_def, ControlFlowVariant::Continue);
    hir.ty_ctxt().fill_variants(
        adt,
        vec![
            VariantDef {
                def: break_variant,
                name: interner.intern(ControlFlowVariant::Break.name()),
                fields: vec![FieldDef {
                    def: break_field,
                    name: None,
                    ty: break_ty,
                }],
            },
            VariantDef {
                def: continue_variant,
                name: interner.intern(ControlFlowVariant::Continue.name()),
                fields: vec![FieldDef {
                    def: continue_field,
                    name: None,
                    ty: continue_ty,
                }],
            },
        ],
    );
    for (index, variant) in ControlFlowVariant::ALL.into_iter().enumerate() {
        hir.insert_variant(
            enum_def,
            interner.intern(variant.name()),
            VariantIdx::from_usize(index),
        );
    }
    hir.ty_ctxt().set_control_flow_adt(adt);

    ControlFlowDefs {
        enum_def,
        adt,
        break_variant,
        continue_variant,
        break_field,
        continue_field,
    }
}

/// Defines one variant and its single positional field.
fn define_variant(
    hir: &mut Hir,
    interner: &Interner,
    enum_def: DefId,
    variant: ControlFlowVariant,
) -> (DefId, DefId) {
    let name = interner.intern(variant.name());
    let variant_def = hir.define(public(DefData::new(
        DefKind::Variant,
        name,
        Span::default(),
        Span::default(),
        Some(enum_def),
        false,
    )));
    let field_name = interner.intern(&format!("#{}", variant as usize));
    let field_def = hir.define(public(DefData::new(
        DefKind::Field,
        field_name,
        Span::default(),
        Span::default(),
        Some(variant_def),
        false,
    )));
    (variant_def, field_def)
}
