//! Compiler-provided operator and propagation protocols.
//!
//! The language reserves trait names for behavior that needs a stable contract
//! across every file: the operator protocols `Iterator`, `IntoIterator`,
//! `Index`, `IndexMut`, `Deref`, and `DerefMut`, the propagation protocols
//! `Try` and `FromResidual`, and the entry conversion protocol `EntryReturn`.
//! This module installs their definitions before user items are collected, so
//! ordinary trait lookup, impl validation, method dispatch, and object-safety
//! checks can use them without a prelude or a second type system.

use seal_def::DefId;
use seal_symbol::Interner;
use seal_ty::{Bound, IntTy, RefKind, TraitMethodReceiver, TraitRef, TyCtxt, TyId, TyKind};

use super::control_flow::{self, ControlFlowDefs};
use super::try_protocol;
use super::{
    build_method, create_assoc_type, create_region_trait, create_trait, install_assoc_type,
    install_trait_definition, param_ty, region_param,
};
use crate::Hir;

/// One compiler-provided protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    /// `Try<Output, Residual>`: a carrier with one propagation behavior.
    Try,
    /// `FromResidual<Residual>`: a destination that accepts a residual.
    FromResidual,
    /// `Iterator`: a cursor with `Item`, `has_next`, and `next`.
    Iterator,
    /// `IntoIterator`: a source with `Item` and `IntoIter`.
    IntoIterator,
    /// `Index<I>`: read-only indexed access with an associated output.
    Index,
    /// `IndexMut<I>`: writable indexed access over the `Index` output.
    IndexMut,
    /// `Deref`: a canonical shared dereference target.
    Deref,
    /// `DerefMut`: a canonical exclusive dereference target.
    DerefMut,
    /// `EntryReturn`: the conversion from an entry point's return value to a
    /// process exit status.
    EntryReturn,
}

impl Protocol {
    /// Every protocol, in installation order.
    pub const ALL: [Self; 9] = [
        Self::Try,
        Self::FromResidual,
        Self::Iterator,
        Self::IntoIterator,
        Self::Index,
        Self::IndexMut,
        Self::Deref,
        Self::DerefMut,
        Self::EntryReturn,
    ];

    /// Returns the source-level trait name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Try => "Try",
            Self::FromResidual => "FromResidual",
            Self::Iterator => "Iterator",
            Self::IntoIterator => "IntoIterator",
            Self::Index => "Index",
            Self::IndexMut => "IndexMut",
            Self::Deref => "Deref",
            Self::DerefMut => "DerefMut",
            Self::EntryReturn => "EntryReturn",
        }
    }

    /// Returns `true` for protocols with compiler-owned sequence behavior.
    ///
    /// Arrays and slices define iteration and indexing themselves, so an
    /// implementation of these protocols for one of them would never be
    /// selected. `Try`, `FromResidual`, `Deref`, `DerefMut`, and `EntryReturn`
    /// do not describe sequence behavior and are not covered by that rule.
    pub(crate) fn is_sequence(self) -> bool {
        matches!(
            self,
            Self::Iterator | Self::IntoIterator | Self::Index | Self::IndexMut
        )
    }

    /// Looks up a protocol by its exact trait name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|protocol| protocol.name() == name)
    }
}

/// One method declared by a compiler-provided protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProtocolMethod {
    /// `Try::branch`.
    Branch,
    /// `FromResidual::from_residual`.
    FromResidual,
    /// `Iterator::has_next`.
    HasNext,
    /// `Iterator::next`.
    Next,
    /// `IntoIterator::iter`.
    Iter,
    /// `Index::index`.
    Index,
    /// `IndexMut::index_mut`.
    IndexMut,
    /// `Deref::deref`.
    Deref,
    /// `DerefMut::deref_mut`.
    DerefMut,
    /// `EntryReturn::into_exit_code`.
    IntoExitCode,
}

impl ProtocolMethod {
    /// Returns the source-level method name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::FromResidual => "from_residual",
            Self::HasNext => "has_next",
            Self::Next => "next",
            Self::Iter => "iter",
            Self::Index => "index",
            Self::IndexMut => "index_mut",
            Self::Deref => "deref",
            Self::DerefMut => "deref_mut",
            Self::IntoExitCode => "into_exit_code",
        }
    }
}

/// The stable definition IDs of the compiler-provided protocols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolDefs {
    try_trait: DefId,
    from_residual_trait: DefId,
    branch: DefId,
    from_residual: DefId,
    iterator: DefId,
    iterator_item: DefId,
    into_iterator: DefId,
    into_iterator_item: DefId,
    into_iterator_into_iter: DefId,
    index: DefId,
    index_mut: DefId,
    index_output: DefId,
    has_next: DefId,
    next: DefId,
    iter: DefId,
    index_fn: DefId,
    index_mut_fn: DefId,
    deref: DefId,
    deref_mut: DefId,
    target: DefId,
    deref_fn: DefId,
    deref_mut_fn: DefId,
    entry_return: DefId,
    into_exit_code: DefId,
}

impl ProtocolDefs {
    /// Returns the trait definition for `protocol`.
    pub fn trait_def(self, protocol: Protocol) -> DefId {
        match protocol {
            Protocol::Try => self.try_trait,
            Protocol::FromResidual => self.from_residual_trait,
            Protocol::Iterator => self.iterator,
            Protocol::IntoIterator => self.into_iterator,
            Protocol::Index => self.index,
            Protocol::IndexMut => self.index_mut,
            Protocol::Deref => self.deref,
            Protocol::DerefMut => self.deref_mut,
            Protocol::EntryReturn => self.entry_return,
        }
    }

    /// Returns the `EntryReturn` trait definition.
    pub fn entry_return(self) -> DefId {
        self.entry_return
    }

    /// Returns the `EntryReturn::into_exit_code` declaration.
    pub fn into_exit_code(self) -> DefId {
        self.into_exit_code
    }

    /// Returns the `Deref::Target` declaration.
    pub fn target(self) -> DefId {
        self.target
    }

    /// Returns the `Iterator::Item` declaration.
    pub fn iterator_item(self) -> DefId {
        self.iterator_item
    }

    /// Returns the `IntoIterator::Item` declaration.
    pub fn into_iterator_item(self) -> DefId {
        self.into_iterator_item
    }

    /// Returns the `IntoIterator::IntoIter` declaration.
    pub fn into_iterator_into_iter(self) -> DefId {
        self.into_iterator_into_iter
    }

    /// Returns the `Index::Output` declaration.
    pub fn index_output(self) -> DefId {
        self.index_output
    }

    /// Returns the method definition for `method` in `protocol`.
    pub fn method(self, protocol: Protocol, method: ProtocolMethod) -> DefId {
        match (protocol, method) {
            (Protocol::Try, ProtocolMethod::Branch) => self.branch,
            (Protocol::FromResidual, ProtocolMethod::FromResidual) => self.from_residual,
            (Protocol::Iterator, ProtocolMethod::HasNext) => self.has_next,
            (Protocol::Iterator, ProtocolMethod::Next) => self.next,
            (Protocol::IntoIterator, ProtocolMethod::Iter) => self.iter,
            (Protocol::Index, ProtocolMethod::Index) => self.index_fn,
            (Protocol::IndexMut, ProtocolMethod::IndexMut) => self.index_mut_fn,
            (Protocol::Deref, ProtocolMethod::Deref) => self.deref_fn,
            (Protocol::DerefMut, ProtocolMethod::DerefMut) => self.deref_mut_fn,
            (Protocol::EntryReturn, ProtocolMethod::IntoExitCode) => self.into_exit_code,
            (_, method) => panic!(
                "protocol `{}` has no method `{}`",
                protocol.name(),
                method.name()
            ),
        }
    }

    /// Returns the protocol that owns `def`, when `def` is one of its traits.
    pub fn protocol_of_trait(self, def: DefId) -> Option<Protocol> {
        Protocol::ALL
            .into_iter()
            .find(|protocol| self.trait_def(*protocol) == def)
    }

    /// Returns the protocol and method named by `def`, when `def` is one of
    /// their method declarations.
    pub fn protocol_method_of(self, def: DefId) -> Option<(Protocol, ProtocolMethod)> {
        [
            (Protocol::Try, ProtocolMethod::Branch),
            (Protocol::FromResidual, ProtocolMethod::FromResidual),
            (Protocol::Iterator, ProtocolMethod::HasNext),
            (Protocol::Iterator, ProtocolMethod::Next),
            (Protocol::IntoIterator, ProtocolMethod::Iter),
            (Protocol::Index, ProtocolMethod::Index),
            (Protocol::IndexMut, ProtocolMethod::IndexMut),
            (Protocol::Deref, ProtocolMethod::Deref),
            (Protocol::DerefMut, ProtocolMethod::DerefMut),
            (Protocol::EntryReturn, ProtocolMethod::IntoExitCode),
        ]
        .into_iter()
        .find(|(protocol, method)| self.method(*protocol, *method) == def)
    }
}

/// Returns `true` when `ty` is an array, a slice, or a reference to either.
///
/// Those targets have compiler-owned iteration and indexing behavior, so a
/// protocol implementation for them would never be selected.
pub(crate) fn is_builtin_sequence(ty_ctxt: &TyCtxt, ty: TyId) -> bool {
    match ty_ctxt.kind(ty) {
        TyKind::Array { .. } | TyKind::Slice { .. } => true,
        TyKind::Ref { pointee, .. } => is_builtin_sequence(ty_ctxt, pointee),
        _ => false,
    }
}

/// Installs `ControlFlow` and every protocol trait into an empty HIR.
pub(crate) fn install(hir: &mut Hir, interner: &Interner) -> (ProtocolDefs, ControlFlowDefs) {
    let control_flow = control_flow::install(hir, interner);
    let try_protocol = try_protocol::install(hir, interner);
    let iterator = install_iterator(hir, interner);
    let into_iterator = install_into_iterator(hir, interner, iterator.trait_def, iterator.item);
    let index = install_index(hir, interner);
    let index_mut = install_index_mut(hir, interner, index.trait_def, index.output);
    let deref = install_deref(hir, interner);
    let deref_mut = install_deref_mut(hir, interner, deref.trait_def, deref.target);
    let entry_return = install_entry_return(hir, interner);

    (
        ProtocolDefs {
            try_trait: try_protocol.trait_def,
            from_residual_trait: try_protocol.from_residual_trait,
            branch: try_protocol.branch,
            from_residual: try_protocol.from_residual,
            iterator: iterator.trait_def,
            iterator_item: iterator.item,
            into_iterator: into_iterator.trait_def,
            into_iterator_item: into_iterator.item,
            into_iterator_into_iter: into_iterator.into_iter,
            index: index.trait_def,
            index_mut: index_mut.trait_def,
            index_output: index.output,
            has_next: iterator.has_next,
            next: iterator.next,
            iter: into_iterator.iter,
            index_fn: index.index,
            index_mut_fn: index_mut.index_mut,
            deref: deref.trait_def,
            deref_mut: deref_mut.trait_def,
            target: deref.target,
            deref_fn: deref.deref,
            deref_mut_fn: deref_mut.deref_mut,
            entry_return: entry_return.trait_def,
            into_exit_code: entry_return.into_exit_code,
        },
        control_flow,
    )
}

struct IteratorDefs {
    trait_def: DefId,
    item: DefId,
    has_next: DefId,
    next: DefId,
}

struct IntoIteratorDefs {
    trait_def: DefId,
    item: DefId,
    into_iter: DefId,
    iter: DefId,
}

struct IndexDefs {
    trait_def: DefId,
    output: DefId,
    index: DefId,
}

struct IndexMutDefs {
    trait_def: DefId,
    index_mut: DefId,
}

struct DerefDefs {
    trait_def: DefId,
    target: DefId,
    deref: DefId,
}

struct DerefMutDefs {
    trait_def: DefId,
    deref_mut: DefId,
}

struct EntryReturnDefs {
    trait_def: DefId,
    into_exit_code: DefId,
}

fn install_iterator(hir: &mut Hir, interner: &Interner) -> IteratorDefs {
    let (trait_def, generics) = create_trait(hir, interner, Protocol::Iterator.name(), &[]);
    let self_ty = param_ty(hir, trait_def, 0);
    let item = create_assoc_type(hir, interner, trait_def, "Item", Vec::new());
    let item_ty = hir
        .ty_ctxt()
        .projection_ty(item.def, self_ty, hir.ty_ctxt().empty_substs());
    let bool_ty = hir.ty_ctxt().bool_ty();
    let (has_next, has_next_def) = build_method(
        hir,
        interner,
        trait_def,
        "has_next",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        }),
        Vec::new(),
        bool_ty,
    );
    let (next, next_def) = build_method(
        hir,
        interner,
        trait_def,
        "next",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        }),
        Vec::new(),
        item_ty,
    );
    install_trait_definition(
        hir,
        interner,
        Protocol::Iterator.name(),
        trait_def,
        generics,
        Vec::new(),
        vec![has_next_def, next_def],
    );
    install_assoc_type(hir, trait_def, item.clone());

    IteratorDefs {
        trait_def,
        item: item.def,
        has_next,
        next,
    }
}

fn install_into_iterator(
    hir: &mut Hir,
    interner: &Interner,
    iterator_trait: DefId,
    iterator_item: DefId,
) -> IntoIteratorDefs {
    let (trait_def, generics) = create_trait(hir, interner, Protocol::IntoIterator.name(), &[]);
    let self_ty = param_ty(hir, trait_def, 0);
    let item = create_assoc_type(hir, interner, trait_def, "Item", Vec::new());
    let item_ty = hir
        .ty_ctxt()
        .projection_ty(item.def, self_ty, hir.ty_ctxt().empty_substs());
    let into_iter = create_assoc_type(hir, interner, trait_def, "IntoIter", Vec::new());
    let into_iter_ty =
        hir.ty_ctxt()
            .projection_ty(into_iter.def, self_ty, hir.ty_ctxt().empty_substs());
    let item_binding = hir.ty_ctxt().bindings(&[(iterator_item, item_ty)]);
    let into_iter = into_iter.with_bound(Bound::Trait(
        TraitRef::new(iterator_trait, into_iter_ty, hir.ty_ctxt().empty_substs())
            .with_bindings(item_binding),
    ));
    let (iter, iter_def) = build_method(
        hir,
        interner,
        trait_def,
        "iter",
        Some(TraitMethodReceiver { reference: None }),
        Vec::new(),
        into_iter_ty,
    );
    install_trait_definition(
        hir,
        interner,
        Protocol::IntoIterator.name(),
        trait_def,
        generics,
        Vec::new(),
        vec![iter_def],
    );
    install_assoc_type(hir, trait_def, item.clone());
    install_assoc_type(hir, trait_def, into_iter.clone());

    IntoIteratorDefs {
        trait_def,
        item: item.def,
        into_iter: into_iter.def,
        iter,
    }
}

fn install_index(hir: &mut Hir, interner: &Interner) -> IndexDefs {
    let (trait_def, generics) =
        create_region_trait(hir, interner, Protocol::Index.name(), &["I"], "a");
    let region = region_param(interner, trait_def, "a");
    let self_ty = param_ty(hir, trait_def, 0);
    let output = create_assoc_type(
        hir,
        interner,
        trait_def,
        "Output",
        vec![Bound::Sized { relaxed: true }],
    );
    let index_ty = param_ty(hir, trait_def, 1);
    let output_ty =
        hir.ty_ctxt()
            .projection_ty(output.def, self_ty, hir.ty_ctxt().substs(&[index_ty]));
    let return_ty = hir
        .ty_ctxt()
        .ref_ty_with_region(RefKind::Shared, region, output_ty);
    let (index, index_def) = build_method(
        hir,
        interner,
        trait_def,
        "index",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        }),
        vec![index_ty],
        return_ty,
    );
    install_trait_definition(
        hir,
        interner,
        Protocol::Index.name(),
        trait_def,
        generics,
        Vec::new(),
        vec![index_def],
    );
    install_assoc_type(hir, trait_def, output.clone());

    IndexDefs {
        trait_def,
        output: output.def,
        index,
    }
}

fn install_index_mut(
    hir: &mut Hir,
    interner: &Interner,
    index_trait: DefId,
    output: DefId,
) -> IndexMutDefs {
    let (trait_def, generics) =
        create_region_trait(hir, interner, Protocol::IndexMut.name(), &["I"], "a");
    let region = region_param(interner, trait_def, "a");
    let self_ty = param_ty(hir, trait_def, 0);
    let index_ty = param_ty(hir, trait_def, 1);
    let output_ty = hir
        .ty_ctxt()
        .projection_ty(output, self_ty, hir.ty_ctxt().substs(&[index_ty]));
    let return_ty = hir
        .ty_ctxt()
        .ref_ty_with_region(RefKind::Exclusive, region, output_ty);
    let (index_mut, index_mut_def) = build_method(
        hir,
        interner,
        trait_def,
        "index_mut",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        }),
        vec![index_ty],
        return_ty,
    );
    let supertrait = TraitRef::new(index_trait, self_ty, hir.ty_ctxt().substs(&[index_ty]));
    install_trait_definition(
        hir,
        interner,
        Protocol::IndexMut.name(),
        trait_def,
        generics,
        vec![supertrait],
        vec![index_mut_def],
    );

    IndexMutDefs {
        trait_def,
        index_mut,
    }
}

fn install_deref(hir: &mut Hir, interner: &Interner) -> DerefDefs {
    let (trait_def, generics) =
        create_region_trait(hir, interner, Protocol::Deref.name(), &[], "a");
    let region = region_param(interner, trait_def, "a");
    let self_ty = param_ty(hir, trait_def, 0);
    let target = create_assoc_type(
        hir,
        interner,
        trait_def,
        "Target",
        vec![Bound::Sized { relaxed: true }],
    );
    let target_ty = hir
        .ty_ctxt()
        .projection_ty(target.def, self_ty, hir.ty_ctxt().empty_substs());
    let return_ty = hir
        .ty_ctxt()
        .ref_ty_with_region(RefKind::Shared, region, target_ty);
    let (deref, deref_def) = build_method(
        hir,
        interner,
        trait_def,
        "deref",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        }),
        Vec::new(),
        return_ty,
    );
    install_trait_definition(
        hir,
        interner,
        Protocol::Deref.name(),
        trait_def,
        generics,
        Vec::new(),
        vec![deref_def],
    );
    install_assoc_type(hir, trait_def, target.clone());

    DerefDefs {
        trait_def,
        target: target.def,
        deref,
    }
}

/// Installs the entry conversion protocol.
///
/// The method consumes the entry point's return value and produces the process
/// exit status. A by-value receiver lets the implementation own the value and
/// decide when its payloads are dropped; `i32` and `()` never reach it, because
/// the compiler accepts those two types directly.
fn install_entry_return(hir: &mut Hir, interner: &Interner) -> EntryReturnDefs {
    let (trait_def, generics) = create_trait(hir, interner, Protocol::EntryReturn.name(), &[]);
    let i32_ty = hir.ty_ctxt().int_ty(IntTy::I32);
    let (into_exit_code, into_exit_code_def) = build_method(
        hir,
        interner,
        trait_def,
        ProtocolMethod::IntoExitCode.name(),
        Some(TraitMethodReceiver { reference: None }),
        Vec::new(),
        i32_ty,
    );
    install_trait_definition(
        hir,
        interner,
        Protocol::EntryReturn.name(),
        trait_def,
        generics,
        Vec::new(),
        vec![into_exit_code_def],
    );

    EntryReturnDefs {
        trait_def,
        into_exit_code,
    }
}

fn install_deref_mut(
    hir: &mut Hir,
    interner: &Interner,
    deref_trait: DefId,
    target: DefId,
) -> DerefMutDefs {
    let (trait_def, generics) =
        create_region_trait(hir, interner, Protocol::DerefMut.name(), &[], "a");
    let region = region_param(interner, trait_def, "a");
    let self_ty = param_ty(hir, trait_def, 0);
    let target_ty = hir
        .ty_ctxt()
        .projection_ty(target, self_ty, hir.ty_ctxt().empty_substs());
    let return_ty = hir
        .ty_ctxt()
        .ref_ty_with_region(RefKind::Exclusive, region, target_ty);
    let (deref_mut, deref_mut_def) = build_method(
        hir,
        interner,
        trait_def,
        "deref_mut",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        }),
        Vec::new(),
        return_ty,
    );
    let supertrait = TraitRef::new(deref_trait, self_ty, hir.ty_ctxt().empty_substs());
    install_trait_definition(
        hir,
        interner,
        Protocol::DerefMut.name(),
        trait_def,
        generics,
        vec![supertrait],
        vec![deref_mut_def],
    );

    DerefMutDefs {
        trait_def,
        deref_mut,
    }
}
