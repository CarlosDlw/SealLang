//! Named regions, inferred region variables, and region lists.
//!
//! A region is a name for a set of loans, never a set of program points: the
//! borrow checker already tracks, for every place, the loans it may hold, and a
//! written region is a name for one of those sets. See
//! `docs/rfcs/0003-lifetime-annotations.md`.
//!
//! Types carry the region a reference or an object was written with, because the
//! checker needs it to relate a value's loans to the parameter a signature
//! names. Type identity does not: every question of the form "is this the same
//! type" erases regions first, so `*'a T` and `*'b T` are one type for
//! unification, trait selection, layout, and monomorphization. That is why this
//! module owns both the representation and [`TyCtxt::erase_regions`], and why
//! callers that compare types use [`TyCtxt::same_type`] instead of comparing
//! [`TyId`]s.

use seal_def::DefId;
use seal_index::newtype_index;
use seal_symbol::Symbol;

use crate::ctxt::TyCtxt;
use crate::fn_ptr::FnPtrDef;
use crate::fn_sig::FnSigDef;
use crate::id::{BindingsId, TyId};
use crate::kind::TyKind;

newtype_index! {
    /// Index of an inferred region in the borrow checker's region table.
    ///
    /// An inferred region is a region variable the checker resolves from
    /// liveness and the may-hold analysis. It is never written by the
    /// programmer, and it never survives monomorphization.
    pub struct RegionVid;
}

newtype_index! {
    /// Index of an interned region list.
    ///
    /// Aggregates and object types store the regions they were written with as
    /// one list, so a type kind stays `Copy`. The empty list is canonical and
    /// shared by every type that carries no region.
    pub struct RegionList;
}

impl RegionList {
    /// The canonical list with no regions.
    ///
    /// The value names the reserved first slot of every
    /// [`TyCtxt`](crate::TyCtxt) region arena.
    pub const EMPTY: Self = match Self::from_u32(0) {
        Some(id) => id,
        None => panic!("zero is a representable index"),
    };
}

/// A region parameter declared by a function, aggregate, trait, impl, or alias.
///
/// The parameter is identified by the declaration that owns it and its position
/// in that declaration's region list. The name is carried for rendering only:
/// lowering guarantees that one owner and index always have one name, exactly as
/// it does for type parameters.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RegionParamId {
    /// The declaration that owns the parameter.
    pub def: DefId,
    /// The parameter's position in the owner's flattened region list.
    pub index: u32,
    /// The name exactly as written, without the leading `'`.
    pub name: Symbol,
}

impl RegionParamId {
    /// Creates the identity of one region parameter.
    pub const fn new(def: DefId, index: u32, name: Symbol) -> Self {
        Self { def, index, name }
    }
}

/// One declared region parameter and its outlives bounds.
///
/// The parameter's identity is [`RegionParamId`]; this record adds the syntax
/// context the name was written with, so a macro-emitted name resolves only in
/// the expansion that wrote it, and the outlives bounds the declaration states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionParamDef {
    /// The parameter's identity and source-level name.
    pub id: RegionParamId,
    /// The syntax context the name was written with.
    pub ctx: seal_symbol::SyntaxContextId,
    /// The span of the declaration, for diagnostics that point at it.
    pub span: seal_span::Span,
}

impl RegionParamDef {
    /// Creates one declared region parameter.
    pub const fn new(
        id: RegionParamId,
        ctx: seal_symbol::SyntaxContextId,
        span: seal_span::Span,
    ) -> Self {
        Self { id, ctx, span }
    }
}

/// What a region denotes.
///
/// The variants are the whole surface: a named parameter, the inferred region of
/// a body, program lifetime, and the erased region of a type that no longer
/// carries a contract.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RegionKind {
    /// Program lifetime: `static`, `const`, and promoted storage.
    Static,
    /// A region parameter named by the declaration that owns it.
    Param(RegionParamId),
    /// A region variable the checker resolves from the body.
    Infer(RegionVid),
    /// No region at all.
    ///
    /// Erasure produces this variant, and every reference the compiler builds
    /// without a written annotation starts here. It compares equal to every
    /// other erased region, which is what makes an unannotated type keep exactly
    /// its previous identity.
    Erased,
}

impl RegionKind {
    /// The erased region.
    pub const ERASED: Self = Self::Erased;

    /// Returns `true` for [`RegionKind::Erased`].
    pub const fn is_erased(self) -> bool {
        matches!(self, Self::Erased)
    }

    /// Returns `true` for [`RegionKind::Static`].
    pub const fn is_static(self) -> bool {
        matches!(self, Self::Static)
    }

    /// Returns `true` for an inferred region.
    pub const fn is_inferred(self) -> bool {
        matches!(self, Self::Infer(_))
    }

    /// Returns the named parameter, if this is one.
    pub const fn param(self) -> Option<RegionParamId> {
        match self {
            Self::Param(param) => Some(param),
            _ => None,
        }
    }
}

impl TyCtxt {
    /// Returns `ty` with every region erased.
    ///
    /// Erasure is total: it rewrites the pointee, the type arguments, the bound
    /// list, and the parameter and result types of a function pointer, so two
    /// types that differ only in regions erase to the same [`TyId`]. It is
    /// idempotent, and a type that carries no region is returned unchanged
    /// rather than re-interned.
    pub fn erase_regions(&self, ty: TyId) -> TyId {
        match self.kind(ty) {
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                let erased = self.erase_regions(pointee);
                if region.is_erased() && erased == pointee {
                    ty
                } else {
                    self.ref_ty_with(kind, erased)
                }
            }
            TyKind::RawPtr { kind, pointee } => {
                let erased = self.erase_regions(pointee);
                if erased == pointee {
                    ty
                } else {
                    self.raw_ptr_ty_with(kind, erased)
                }
            }
            TyKind::Array { element, length } => {
                let erased = self.erase_regions(element);
                if erased == element {
                    ty
                } else {
                    self.array_ty_with(erased, length)
                }
            }
            TyKind::Slice { element } => {
                let erased = self.erase_regions(element);
                if erased == element {
                    ty
                } else {
                    self.slice_ty(erased)
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = self.tuple_elements(tuple);
                let erased: Vec<TyId> = elements
                    .iter()
                    .map(|element| self.erase_regions(*element))
                    .collect();
                if erased == elements {
                    ty
                } else {
                    self.tuple_ty(&erased)
                }
            }
            TyKind::Adt { adt, args, regions } => {
                let arguments = self.substs_args(args);
                let erased_arguments: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.erase_regions(ty))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let erased_args = if erased_arguments == arguments {
                    args
                } else {
                    self.generic_substs(&erased_arguments)
                };
                if erased_args == args && regions == RegionList::EMPTY {
                    ty
                } else {
                    self.adt_ty_with(adt, erased_args)
                }
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions,
                region,
            } => {
                let arguments = self.substs_args(args);
                let erased_arguments: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.erase_regions(ty))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let erased_args = if erased_arguments == arguments {
                    args
                } else {
                    self.generic_substs(&erased_arguments)
                };
                let erased_bindings = self.erase_binding_types(bindings);
                let erased_regions = self.erased_region_list(regions);
                if erased_args == args
                    && erased_bindings == bindings
                    && erased_regions == regions
                    && region.is_erased()
                {
                    ty
                } else {
                    self.dyn_ty_with_regions(
                        trait_def,
                        erased_args,
                        erased_bindings,
                        erased_regions,
                        RegionKind::Erased,
                    )
                }
            }
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                let erased_self = self.erase_regions(self_ty);
                let arguments = self.substs_args(args);
                let erased_arguments: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.erase_regions(ty))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let erased_args = if erased_arguments == arguments {
                    args
                } else {
                    self.generic_substs(&erased_arguments)
                };
                if erased_self == self_ty && erased_args == args {
                    ty
                } else {
                    self.projection_ty(assoc, erased_self, erased_args)
                }
            }
            TyKind::FnSig(id) => {
                let signature = self.fn_sig(id);
                let params: Vec<TyId> = signature
                    .params
                    .iter()
                    .map(|parameter| self.erase_regions(*parameter))
                    .collect();
                let ret = self.erase_regions(signature.ret);
                if params == signature.params && ret == signature.ret {
                    ty
                } else {
                    self.fn_sig_ty(FnSigDef {
                        abi: signature.abi,
                        params,
                        ret,
                        variadic: signature.variadic,
                    })
                }
            }
            TyKind::FnPtr(id) => {
                let definition = self.fn_ptr_def(id);
                let params: Vec<TyId> = definition
                    .params
                    .iter()
                    .map(|parameter| self.erase_regions(*parameter))
                    .collect();
                let ret = self.erase_regions(definition.ret);
                if params == definition.params && ret == definition.ret {
                    ty
                } else {
                    self.fn_ptr_ty(FnPtrDef {
                        params,
                        ret,
                        is_unsafe: definition.is_unsafe,
                    })
                }
            }
            _ => ty,
        }
    }

    /// Erases the regions of every type in a binding list.
    /// Returns `list` with every entry erased.
    ///
    /// The length stays the same: one erased entry still says the instance
    /// promises nothing at that position.
    fn erased_region_list(&self, list: RegionList) -> RegionList {
        let items = self.region_list_items(list);
        if items.iter().all(|region| region.is_erased()) {
            return list;
        }
        let erased = vec![RegionKind::Erased; items.len()];
        self.region_list(&erased)
    }

    /// Replaces the region parameters of `owner` inside a region list.
    fn replaced_region_list(
        &self,
        owner: DefId,
        list: RegionList,
        regions: &[RegionKind],
    ) -> RegionList {
        let items = self.region_list_items(list);
        let replaced: Vec<RegionKind> = items
            .iter()
            .map(|region| resolve_region(owner, *region, regions))
            .collect();
        if replaced == items {
            list
        } else {
            self.region_list(&replaced)
        }
    }

    fn erase_binding_types(&self, bindings: BindingsId) -> BindingsId {
        if bindings == BindingsId::EMPTY {
            return bindings;
        }
        let entries = self.bindings_entries(bindings);
        let erased: Vec<(DefId, TyId)> = entries
            .iter()
            .map(|(assoc, ty)| (*assoc, self.erase_regions(*ty)))
            .collect();
        if erased == entries {
            bindings
        } else {
            self.bindings(&erased)
        }
    }

    /// Returns `true` when two types are the same type.
    ///
    /// Regions are a contract about loans and are never part of type identity,
    /// so this compares the erased forms. Use it wherever two [`TyId`]s are
    /// compared as types: a bare `==` distinguishes annotations that no check
    /// should distinguish.
    pub fn same_type(&self, left: TyId, right: TyId) -> bool {
        left == right || self.erase_regions(left) == self.erase_regions(right)
    }

    /// Returns `true` when no region in `ty` is a parameter or an inference
    /// variable.
    ///
    /// Monomorphization and code generation require this: a type that still
    /// carries a contract was not erased at the boundary.
    pub fn is_region_erased(&self, ty: TyId) -> bool {
        match self.kind(ty) {
            TyKind::Ref {
                region, pointee, ..
            } => region.is_erased() && self.is_region_erased(pointee),
            TyKind::RawPtr { pointee, .. } => self.is_region_erased(pointee),
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.is_region_erased(element)
            }
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .into_iter()
                .all(|element| self.is_region_erased(element)),
            TyKind::Adt { args, regions, .. } => {
                self.region_list_items(regions)
                    .iter()
                    .all(|region| region.is_erased())
                    && self
                        .type_args(args)
                        .into_iter()
                        .all(|argument| self.is_region_erased(argument))
            }
            TyKind::Dyn {
                args,
                bindings,
                regions,
                region,
                ..
            } => {
                region.is_erased()
                    && self
                        .region_list_items(regions)
                        .into_iter()
                        .all(|entry| entry.is_erased())
                    && self
                        .type_args(args)
                        .into_iter()
                        .all(|argument| self.is_region_erased(argument))
                    && self
                        .bindings_entries(bindings)
                        .into_iter()
                        .all(|(_, ty)| self.is_region_erased(ty))
            }
            TyKind::Projection { self_ty, args, .. } => {
                self.is_region_erased(self_ty)
                    && self
                        .type_args(args)
                        .into_iter()
                        .all(|argument| self.is_region_erased(argument))
            }
            TyKind::FnSig(id) => {
                let signature = self.fn_sig(id);
                signature
                    .params
                    .iter()
                    .all(|parameter| self.is_region_erased(*parameter))
                    && self.is_region_erased(signature.ret)
            }
            TyKind::FnPtr(id) => {
                let definition = self.fn_ptr_def(id);
                definition
                    .params
                    .iter()
                    .all(|parameter| self.is_region_erased(*parameter))
                    && self.is_region_erased(definition.ret)
            }
            _ => true,
        }
    }

    /// Returns the region list of an aggregate type.
    pub fn adt_regions(&self, ty: TyId) -> Option<RegionList> {
        match self.kind(ty) {
            TyKind::Adt { regions, .. } => Some(regions),
            _ => None,
        }
    }

    /// Returns the region an object type was written with.
    pub fn dyn_region(&self, ty: TyId) -> Option<RegionKind> {
        match self.kind(ty) {
            TyKind::Dyn { region, .. } => Some(region),
            _ => None,
        }
    }

    /// Returns the regions an object type names for its trait's parameters.
    pub fn dyn_regions(&self, ty: TyId) -> RegionList {
        match self.kind(ty) {
            TyKind::Dyn { regions, .. } => regions,
            _ => RegionList::EMPTY,
        }
    }

    /// Returns the region a reference type was written with.
    pub fn ref_region(&self, ty: TyId) -> Option<RegionKind> {
        match self.kind(ty) {
            TyKind::Ref { region, .. } => Some(region),
            _ => None,
        }
    }

    /// Returns the kind, region, and pointee of a reference type.
    pub fn ref_parts_with_region(&self, ty: TyId) -> Option<(crate::RefKind, RegionKind, TyId)> {
        match self.kind(ty) {
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => Some((kind, region, pointee)),
            _ => None,
        }
    }

    /// Collects every non-erased region `ty` carries, without duplicates.
    ///
    /// The order is the order of first appearance, which is the order a signature
    /// wrote its regions in. A type that carries no region produces nothing, so an
    /// unannotated signature stays distinguishable from an annotated one.
    pub fn collect_regions(&self, ty: TyId, out: &mut Vec<RegionKind>) {
        let push = |region: RegionKind, out: &mut Vec<RegionKind>| {
            if !region.is_erased() && !out.contains(&region) {
                out.push(region);
            }
        };
        match self.kind(ty) {
            TyKind::Ref {
                region, pointee, ..
            } => {
                push(region, out);
                self.collect_regions(pointee, out);
            }
            TyKind::RawPtr { pointee, .. } => self.collect_regions(pointee, out),
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.collect_regions(element, out)
            }
            TyKind::Tuple(tuple) => {
                for element in self.tuple_elements(tuple) {
                    self.collect_regions(element, out);
                }
            }
            TyKind::Adt {
                args,
                regions: list,
                ..
            } => {
                for region in self.region_list_items(list) {
                    push(region, out);
                }
                for argument in self.type_args(args) {
                    self.collect_regions(argument, out);
                }
            }
            TyKind::Dyn {
                args,
                bindings,
                regions: list,
                region,
                ..
            } => {
                push(region, out);
                for entry in self.region_list_items(list) {
                    push(entry, out);
                }
                for argument in self.type_args(args) {
                    self.collect_regions(argument, out);
                }
                for (_, bound) in self.bindings_entries(bindings) {
                    self.collect_regions(bound, out);
                }
            }
            TyKind::Projection { self_ty, args, .. } => {
                self.collect_regions(self_ty, out);
                for argument in self.type_args(args) {
                    self.collect_regions(argument, out);
                }
            }
            TyKind::FnSig(id) => {
                let signature = self.fn_sig(id);
                for parameter in signature.params {
                    self.collect_regions(parameter, out);
                }
                self.collect_regions(signature.ret, out);
            }
            // A function pointer carries no loan: its regions are universal over
            // the pointer, so a call chooses them and the value itself holds
            // none. Collecting them would make a stored pointer look like it
            // borrowed from its own signature.
            TyKind::FnPtr(_) => {}
            _ => {}
        }
    }

    /// Returns the regions `ty` carries, without duplicates.
    pub fn regions_of(&self, ty: TyId) -> Vec<RegionKind> {
        let mut regions = Vec::new();
        self.collect_regions(ty, &mut regions);
        regions
    }

    /// Applies an instance's region list to a type written with the instance's
    /// region parameters.
    ///
    /// The list is positional: entry `i` replaces the parameter `owner` declares
    /// at position `i`. An empty list leaves the type untouched, so an instance
    /// that writes no region costs nothing.
    pub fn apply_region_list(&self, owner: DefId, ty: TyId, regions: RegionList) -> TyId {
        if self.region_list_len(regions) == 0 {
            return ty;
        }
        let items = self.region_list_items(regions);
        self.substitute_regions(owner, ty, &items)
    }

    /// Replaces the region parameters of `owner` in `ty` with the regions at
    /// their positions.
    ///
    /// The caller supplies one region for each parameter of the instance that
    /// `ty` names. A parameter outside the list is replaced by
    /// [`RegionKind::Erased`] rather than read out of bounds; a type that
    /// mentions a region the instance does not carry already failed the
    /// declaration check.
    ///
    /// Only parameters declared by `owner` are replaced: a type argument may
    /// itself be an aggregate instantiated by an enclosing item, and its regions
    /// belong to that item, not to the aggregate being substituted.
    pub fn substitute_regions(&self, owner: DefId, ty: TyId, regions: &[RegionKind]) -> TyId {
        match self.kind(ty) {
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                let resolved = resolve_region(owner, region, regions);
                let substituted = self.substitute_regions(owner, pointee, regions);
                if resolved == region && substituted == pointee {
                    ty
                } else {
                    self.ref_ty_with_region(kind, resolved, substituted)
                }
            }
            TyKind::RawPtr { kind, pointee } => {
                let substituted = self.substitute_regions(owner, pointee, regions);
                if substituted == pointee {
                    ty
                } else {
                    self.raw_ptr_ty_with(kind, substituted)
                }
            }
            TyKind::Array { element, length } => {
                let substituted = self.substitute_regions(owner, element, regions);
                if substituted == element {
                    ty
                } else {
                    self.array_ty_with(substituted, length)
                }
            }
            TyKind::Slice { element } => {
                let substituted = self.substitute_regions(owner, element, regions);
                if substituted == element {
                    ty
                } else {
                    self.slice_ty(substituted)
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = self.tuple_elements(tuple);
                let substituted: Vec<TyId> = elements
                    .iter()
                    .map(|element| self.substitute_regions(owner, *element, regions))
                    .collect();
                if substituted == elements {
                    ty
                } else {
                    self.tuple_ty(&substituted)
                }
            }
            TyKind::Adt {
                adt,
                args,
                regions: list,
            } => {
                let arguments = self.substs_args(args);
                let substituted: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.substitute_regions(owner, ty, regions))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let substituted_args = if substituted == arguments {
                    args
                } else {
                    self.generic_substs(&substituted)
                };
                let items = self.region_list_items(list);
                let substituted_items: Vec<RegionKind> = items
                    .iter()
                    .map(|region| resolve_region(owner, *region, regions))
                    .collect();
                let substituted_list = if substituted_items == items {
                    list
                } else {
                    self.region_list(&substituted_items)
                };
                if substituted_args == args && substituted_list == list {
                    ty
                } else {
                    self.adt_ty_with_regions(adt, substituted_args, substituted_list)
                }
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions: list,
                region,
            } => {
                let arguments = self.substs_args(args);
                let substituted: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.substitute_regions(owner, ty, regions))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let substituted_args = if substituted == arguments {
                    args
                } else {
                    self.generic_substs(&substituted)
                };
                let substituted_bindings =
                    self.substitute_region_bindings(owner, bindings, regions);
                let substituted_list = self.replaced_region_list(owner, list, regions);
                let substituted_region = resolve_region(owner, region, regions);
                if substituted_args == args
                    && substituted_bindings == bindings
                    && substituted_list == list
                    && substituted_region == region
                {
                    ty
                } else {
                    self.dyn_ty_with_regions(
                        trait_def,
                        substituted_args,
                        substituted_bindings,
                        substituted_list,
                        substituted_region,
                    )
                }
            }
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                let substituted_self = self.substitute_regions(owner, self_ty, regions);
                let arguments = self.substs_args(args);
                let substituted: Vec<crate::GenericArg> = arguments
                    .iter()
                    .map(|argument| match *argument {
                        crate::GenericArg::Type(ty) => {
                            crate::GenericArg::Type(self.substitute_regions(owner, ty, regions))
                        }
                        crate::GenericArg::Const(value) => crate::GenericArg::Const(value),
                    })
                    .collect();
                let substituted_args = if substituted == arguments {
                    args
                } else {
                    self.generic_substs(&substituted)
                };
                if substituted_self == self_ty && substituted_args == args {
                    ty
                } else {
                    self.projection_ty(assoc, substituted_self, substituted_args)
                }
            }
            TyKind::FnSig(id) => {
                let signature = self.fn_sig(id);
                let params = self.substitute_region_list(owner, &signature.params, regions);
                let ret = self.substitute_regions(owner, signature.ret, regions);
                if params == signature.params && ret == signature.ret {
                    ty
                } else {
                    self.fn_sig_ty(FnSigDef {
                        abi: signature.abi,
                        params,
                        ret,
                        variadic: signature.variadic,
                    })
                }
            }
            TyKind::FnPtr(id) => {
                let definition = self.fn_ptr_def(id);
                let params = self.substitute_region_list(owner, &definition.params, regions);
                let ret = self.substitute_regions(owner, definition.ret, regions);
                if params == definition.params && ret == definition.ret {
                    ty
                } else {
                    self.fn_ptr_ty(FnPtrDef {
                        params,
                        ret,
                        is_unsafe: definition.is_unsafe,
                    })
                }
            }
            _ => ty,
        }
    }

    /// Replaces region parameters in every type of a list.
    fn substitute_region_list(
        &self,
        owner: DefId,
        types: &[TyId],
        regions: &[RegionKind],
    ) -> Vec<TyId> {
        types
            .iter()
            .map(|ty| self.substitute_regions(owner, *ty, regions))
            .collect()
    }

    /// Replaces region parameters in every type of a binding list.
    fn substitute_region_bindings(
        &self,
        owner: DefId,
        bindings: BindingsId,
        regions: &[RegionKind],
    ) -> BindingsId {
        if bindings == BindingsId::EMPTY {
            return bindings;
        }
        let entries = self.bindings_entries(bindings);
        let substituted: Vec<(DefId, TyId)> = entries
            .iter()
            .map(|(assoc, ty)| (*assoc, self.substitute_regions(owner, *ty, regions)))
            .collect();
        if substituted == entries {
            bindings
        } else {
            self.bindings(&substituted)
        }
    }
}

/// Maps one region parameter of `owner` to the region at its position.
///
/// A parameter another declaration owns is left alone: an aggregate used as a
/// type argument carries the regions of the item that wrote it, and substituting
/// the instance's own list must not rewrite them.
fn resolve_region(owner: DefId, region: RegionKind, regions: &[RegionKind]) -> RegionKind {
    match region.param() {
        Some(param) if param.def == owner => regions
            .get(param.index as usize)
            .copied()
            .unwrap_or(RegionKind::Erased),
        Some(_) | None => region,
    }
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_index::Idx;
    use seal_symbol::Interner;

    use super::{RegionKind, RegionList, RegionParamId};
    use crate::{IntTy, RefKind, RegionVid, TyCtxt, TyKind};

    fn def(index: u32) -> DefId {
        DefId::from_u32(index).expect("test definitions are small")
    }

    fn param(interner: &Interner, index: u32) -> RegionKind {
        let name = if index == 0 { "a" } else { "b" };
        RegionKind::Param(RegionParamId::new(def(1), index, interner.intern(name)))
    }

    #[test]
    fn the_erased_region_reports_no_contract() {
        assert!(RegionKind::ERASED.is_erased());
        assert!(!RegionKind::ERASED.is_static());
        assert!(!RegionKind::ERASED.is_inferred());
        assert_eq!(RegionKind::ERASED.param(), None);
    }

    #[test]
    fn an_inferred_region_is_neither_static_nor_erased() {
        let region = RegionKind::Infer(RegionVid::new(0));
        assert!(region.is_inferred());
        assert!(!region.is_static());
        assert!(!region.is_erased());
        assert_eq!(region.param(), None);
        assert_ne!(region, RegionKind::ERASED);
    }

    #[test]
    fn a_named_region_reports_its_parameter() {
        let interner = Interner::new();
        let id = RegionParamId::new(def(7), 2, interner.intern("a"));
        let region = RegionKind::Param(id);
        assert_eq!(region.param(), Some(id));
        assert!(!region.is_erased());
        assert!(!region.is_inferred());
        assert_eq!(id.index, 2);
    }

    #[test]
    fn the_empty_region_list_is_canonical() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        assert_eq!(ctxt.region_list(&[]), ctxt.empty_region_list());
        assert_eq!(ctxt.region_list_len(ctxt.empty_region_list()), 0);
        // A named list never reuses the reserved empty slot.
        let named = ctxt.region_list(&[param(&interner, 0)]);
        assert_ne!(named, ctxt.empty_region_list());
        assert_eq!(ctxt.region_list_len(named), 1);
        assert_eq!(
            ctxt.region_list(&[param(&interner, 0)]),
            named,
            "interning is canonical"
        );
    }

    #[test]
    fn a_reference_keeps_its_region_and_erases_to_the_plain_form() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let named_region = param(&interner, 0);
        let int = ctxt.int_ty(IntTy::I32);
        let named = ctxt.ref_ty_with_region(RefKind::Shared, named_region, int);
        let plain = ctxt.ref_ty(int);
        assert_ne!(named, plain);
        assert_eq!(ctxt.ref_region(named), Some(named_region));
        assert_eq!(
            ctxt.ref_parts_with_region(named),
            Some((RefKind::Shared, named_region, int))
        );
        assert_eq!(ctxt.erase_regions(named), plain);
        assert!(ctxt.is_region_erased(plain));
        assert!(!ctxt.is_region_erased(named));
        assert!(ctxt.same_type(named, plain));
    }

    #[test]
    fn erasure_is_idempotent_and_reaches_every_position() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let region = param(&interner, 0);
        let int = ctxt.int_ty(IntTy::I32);
        let inner = ctxt.ref_ty_with_region(RefKind::Exclusive, region, int);
        let outer = ctxt.ref_ty_with_region(RefKind::Shared, region, inner);
        let tuple = ctxt.tuple_ty(&[outer, ctxt.array_ty(inner, 4)]);
        let erased = ctxt.erase_regions(tuple);
        assert!(ctxt.is_region_erased(erased));
        assert_eq!(ctxt.erase_regions(erased), erased);
        assert_ne!(erased, tuple);
    }

    #[test]
    fn an_aggregate_carries_a_region_list_and_erases_it() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(def(9), interner.intern("Held"), crate::AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let args = ctxt.substs(&[int]);
        let list = ctxt.region_list(&[param(&interner, 0)]);
        let annotated = ctxt.adt_ty_with_regions(adt, args, list);
        let plain = ctxt.adt_ty_with(adt, args);
        assert_eq!(ctxt.adt_regions(annotated), Some(list));
        assert_ne!(annotated, plain);
        assert_eq!(ctxt.erase_regions(annotated), plain);
        assert!(ctxt.same_type(annotated, plain));
        assert!(!ctxt.is_region_erased(annotated));
    }

    #[test]
    fn an_object_carries_its_region_and_erases_it() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let region = param(&interner, 0);
        let trait_def = def(3);
        let object = ctxt.dyn_ty_with_region(
            trait_def,
            ctxt.empty_substs(),
            crate::BindingsId::EMPTY,
            region,
        );
        let plain = ctxt.dyn_ty(trait_def, ctxt.empty_substs());
        assert_eq!(ctxt.dyn_region(object), Some(region));
        assert_ne!(object, plain);
        assert_eq!(ctxt.erase_regions(object), plain);
    }

    #[test]
    fn substitution_preserves_regions() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param_ty = ctxt.push_param(def(4), def(5), 0, interner.intern("T"));
        let region = param(&interner, 1);
        let template = ctxt.ref_ty_with_region(RefKind::Shared, region, ctxt.param_ty(param_ty));
        let int = ctxt.int_ty(IntTy::I32);
        let substituted = ctxt.substitute(template, ctxt.substs(&[int]));
        assert_eq!(
            substituted,
            ctxt.ref_ty_with_region(RefKind::Shared, region, int)
        );
    }

    #[test]
    fn scalar_queries_ignore_regions() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let region = param(&interner, 0);
        let int = ctxt.int_ty(IntTy::I32);
        let annotated = ctxt.ref_ty_with_region(RefKind::Shared, region, int);
        let plain = ctxt.ref_ty(int);
        assert_eq!(ctxt.is_copy(annotated), ctxt.is_copy(plain));
        assert_eq!(ctxt.is_sized(annotated), ctxt.is_sized(plain));
        assert_eq!(ctxt.needs_drop(annotated), ctxt.needs_drop(plain));
        assert_eq!(
            ctxt.contains_reference(annotated),
            ctxt.contains_reference(plain)
        );
        assert!(ctxt.is_copy(plain));
        assert!(ctxt.is_sized(plain));
        assert!(!ctxt.needs_drop(plain));
        assert!(ctxt.contains_reference(plain));
    }

    #[test]
    fn erasure_commutes_with_substitution() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param_ty = ctxt.push_param(def(12), def(13), 0, interner.intern("T"));
        let region = param(&interner, 0);
        let template = ctxt.ref_ty_with_region(RefKind::Shared, region, ctxt.param_ty(param_ty));
        let int = ctxt.int_ty(IntTy::I32);
        let substs = ctxt.substs(&[int]);
        assert_eq!(
            ctxt.erase_regions(ctxt.substitute(template, substs)),
            ctxt.substitute(ctxt.erase_regions(template), substs)
        );
    }

    #[test]
    fn region_substitution_replaces_parameters_by_position() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(11);
        let first = RegionKind::Param(RegionParamId::new(owner, 0, interner.intern("a")));
        let second = RegionKind::Param(RegionParamId::new(owner, 1, interner.intern("b")));
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(owner, interner.intern("Pair"), crate::AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let list = ctxt.region_list(&[first, second]);
        let reference = ctxt.ref_ty_with_region(RefKind::Shared, first, int);
        let aggregate = ctxt.adt_ty_with_regions(adt, ctxt.substs(&[reference]), list);
        let substituted = ctxt.substitute_regions(owner, aggregate, &[RegionKind::Static, second]);
        let TyKind::Adt { args, regions, .. } = ctxt.kind(substituted) else {
            panic!("the aggregate stays an aggregate");
        };
        let TyKind::Ref { region, .. } = ctxt.kind(ctxt.type_args(args)[0]) else {
            panic!("the argument stays a reference");
        };
        assert_eq!(region, RegionKind::Static);
        assert_eq!(
            ctxt.region_list_items(regions),
            vec![RegionKind::Static, second]
        );
    }

    #[test]
    fn substitution_leaves_regions_of_another_owner_alone() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let outer = def(20);
        let inner = def(21);
        let outer_region = RegionKind::Param(RegionParamId::new(outer, 0, interner.intern("a")));
        let inner_region = RegionKind::Param(RegionParamId::new(inner, 0, interner.intern("b")));
        let int = ctxt.int_ty(IntTy::I32);
        let inner_adt = ctxt.push_adt(inner, interner.intern("Held"), crate::AdtKind::Struct);
        ctxt.set_generic_count(inner_adt, 1);
        let reference = ctxt.ref_ty_with_region(RefKind::Shared, inner_region, int);
        let held = ctxt.adt_ty_with_regions(
            inner_adt,
            ctxt.substs(&[reference]),
            ctxt.region_list(&[inner_region]),
        );
        let substituted = ctxt.apply_region_list(
            outer,
            held,
            ctxt.region_list(&[outer_region, RegionKind::Static]),
        );
        assert_eq!(substituted, held, "the inner instance keeps its region");
    }

    #[test]
    fn two_trait_references_that_differ_only_in_region_are_equal() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(31);
        let int = ctxt.int_ty(IntTy::I32);
        let trait_def = def(32);
        let args = ctxt.empty_substs();
        let first = RegionKind::Param(RegionParamId::new(owner, 0, interner.intern("a")));
        let second = RegionKind::Param(RegionParamId::new(owner, 1, interner.intern("b")));
        let left =
            crate::TraitRef::new(trait_def, int, args).with_regions(ctxt.region_list(&[first]));
        let right =
            crate::TraitRef::new(trait_def, int, args).with_regions(ctxt.region_list(&[second]));
        assert_eq!(left, right, "a region is not part of trait identity");
        let mut set = std::collections::HashSet::new();
        set.insert(left);
        set.insert(right);
        assert_eq!(set.len(), 1, "the hash agrees with the equality");
    }

    #[test]
    fn erasing_an_object_keeps_its_region_list_length() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(33);
        let param = RegionKind::Param(RegionParamId::new(owner, 0, interner.intern("a")));
        let object = ctxt.dyn_ty_with_regions(
            def(34),
            ctxt.empty_substs(),
            crate::BindingsId::EMPTY,
            ctxt.region_list(&[param]),
            param,
        );
        let erased = ctxt.erase_regions(object);
        let TyKind::Dyn {
            regions, region, ..
        } = ctxt.kind(erased)
        else {
            panic!("the object stays an object");
        };
        let items = ctxt.region_list_items(regions);
        assert_eq!(items.len(), 1, "the list keeps one entry per parameter");
        assert!(items[0].is_erased());
        assert!(region.is_erased(), "the object's own region is erased too");
        assert!(ctxt.is_region_erased(erased));
    }

    #[test]
    fn substitution_replaces_an_owner_region_inside_an_object() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(35);
        let param = RegionKind::Param(RegionParamId::new(owner, 0, interner.intern("a")));
        let object = ctxt.dyn_ty_with_regions(
            def(36),
            ctxt.empty_substs(),
            crate::BindingsId::EMPTY,
            ctxt.region_list(&[param]),
            param,
        );
        let substituted = ctxt.substitute_regions(owner, object, &[RegionKind::Static]);
        let TyKind::Dyn {
            regions, region, ..
        } = ctxt.kind(substituted)
        else {
            panic!("the object stays an object");
        };
        assert_eq!(ctxt.region_list_items(regions), vec![RegionKind::Static]);
        assert_eq!(region, RegionKind::Static);
    }

    #[test]
    fn an_object_without_regions_interning_is_unchanged() {
        let ctxt = TyCtxt::new();
        let trait_def = def(37);
        let args = ctxt.empty_substs();
        let bindings = crate::BindingsId::EMPTY;
        assert_eq!(
            ctxt.dyn_ty_with(trait_def, args, bindings),
            ctxt.dyn_ty_with_regions(
                trait_def,
                args,
                bindings,
                RegionList::EMPTY,
                RegionKind::Erased
            ),
            "the old constructor and an empty list are the same type"
        );
    }

    #[test]
    fn an_instance_list_of_erased_regions_is_erased() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(def(30), interner.intern("Held"), crate::AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let list = ctxt.region_list(&[RegionKind::Erased]);
        let erased = ctxt.adt_ty_with_regions(adt, ctxt.substs(&[int]), list);
        assert!(ctxt.is_region_erased(erased));
        assert_eq!(
            ctxt.erase_regions(erased),
            ctxt.adt_ty_with(adt, ctxt.substs(&[int]))
        );
    }
}
