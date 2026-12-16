//! A frozen copy of the program a batch of runs may read off the pass.
//!
//! The lowering pass owns tables behind `RefCell` and `Cell`, so a worker thread
//! cannot borrow them. A snapshot is the other half of that contract: the same
//! answers, owned by the worker, so [`crate::Env`] can be implemented over tables
//! that are `Send` and never change while the batch runs.
//!
//! The copy is exact, not partial. The type context, its arena, and the
//! declaration tables are cloned as they are, so an id means the same type or
//! definition in every worker that holds a copy, and a run cannot meet a body or
//! a type its snapshot lacks. The cost is one clone per worker per batch — the
//! tables of the package — instead of a `Missing*` answer at every read, which is
//! the trade this design takes (decision D50).
//!
//! Two things are deliberately shared: the bodies (an `Arc` each, so a batch of
//! two hundred invocations of one definition holds one copy of every body) and
//! the interner, whose locks make a symbol interned on a worker readable on the
//! pass.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use seal_def::{DefId, Definitions};
use seal_hir::{ExternFunction, Hir, HostFunction};
use seal_mir::{Body, Mir};
use seal_symbol::{Interner, Symbol};
use seal_ty::{
    AdtDef, AdtId, SubstsId, TraitDef, TraitImplDef, TraitRef, TupleId, TyCtxt, TyId, TyKind,
    TypeView, UintTy, VariantIdx,
};

use crate::env::{DefinitionFacts, Env};

/// The program, frozen for a batch of runs.
///
/// The view is shared by value: a worker holds a handle, and the tables are
/// plain data, so every handle answers every question identically.
#[derive(Clone)]
pub struct Snapshot {
    /// The type context, owned behind a lock and shared by every handle.
    ///
    /// The context's caches are interior-mutable, so a shared snapshot needs a
    /// lock around it. The lock is what makes one frozen program enough for
    /// every worker: copying the context per worker costs more than the runs it
    /// would serve (decision D58).
    ty: Arc<Mutex<TyCtxt>>,
    /// The declaration table, copied whole.
    definitions: Definitions,
    /// Every body the batch may call, shared with the table it came from.
    bodies: HashMap<DefId, Arc<Body>>,
    /// The host operations the program declares.
    hosts: HashMap<DefId, HostFunction>,
    /// The external declarations the program names.
    externs: HashMap<DefId, ExternFunction>,
    /// The aggregate each variant name belongs to.
    variants: HashMap<(DefId, Symbol), VariantIdx>,
    /// The closure that owns each aggregate, when one does.
    closures: HashMap<AdtId, DefId>,
    /// The interner every run in the batch and the front end share.
    interner: Arc<Interner>,
}

impl Snapshot {
    /// Freezes one package's program.
    ///
    /// `mir` may be the whole package's table or the unit's own; the snapshot
    /// holds every body it names, so a caller that passes the package's table
    /// makes every reachable body available to the batch.
    pub fn new(hir: &Hir, mir: &Mir, interner: Arc<Interner>) -> Self {
        let bodies = mir
            .bodies()
            .iter()
            .map(|body| (body.owner, Arc::clone(body)))
            .collect();
        let mut snapshot = Self::of_tables(hir, interner);
        snapshot.bodies = bodies;
        snapshot
    }

    /// Returns a frozen view of the tables, with no unit body.
    ///
    /// A macro definition's body belongs to the definition, not to the unit, so a
    /// run that only executes definitions reads the tables and the hosts and never
    /// asks for a unit body.
    pub fn of_tables(hir: &Hir, interner: Arc<Interner>) -> Self {
        Self {
            ty: Arc::new(Mutex::new(hir.ty_ctxt().clone())),
            definitions: hir.definitions().clone(),
            bodies: HashMap::new(),
            hosts: hir
                .host_function_table()
                .iter()
                .map(|(def, host)| (*def, host.clone()))
                .collect(),
            externs: hir
                .extern_function_table()
                .iter()
                .map(|(def, declaration)| (*def, declaration.clone()))
                .collect(),
            variants: hir
                .variant_table()
                .iter()
                .map(|(key, variant)| (*key, *variant))
                .collect(),
            closures: hir
                .closure_adt_table()
                .iter()
                .map(|(adt, def)| (*adt, *def))
                .collect(),
            interner,
        }
    }

    /// Returns the number of bodies the snapshot holds.
    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// Borrows the type context for one question.
    ///
    /// The lock is held for the duration of one answer, never across a run: a
    /// worker asks, gets a value, and releases, so eight workers interleave
    /// instead of queueing behind a whole invocation.
    fn ty(&self) -> MutexGuard<'_, TyCtxt> {
        self.ty
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl TypeView for Snapshot {
    fn kind(&self, ty: TyId) -> TyKind {
        self.ty().kind(ty)
    }

    fn adt(&self, adt: AdtId) -> AdtDef {
        self.ty().adt(adt)
    }

    fn needs_drop(&self, ty: TyId) -> bool {
        self.ty().needs_drop(ty)
    }

    fn drop_method(&self, adt: AdtId) -> Option<DefId> {
        self.ty().drop_method(adt)
    }

    fn tuple_len(&self, tuple: TupleId) -> usize {
        self.ty().tuple_len(tuple)
    }

    fn tuple_element(&self, tuple: TupleId, index: usize) -> Option<TyId> {
        self.ty().tuple_element(tuple, index)
    }

    fn tuple_elements(&self, tuple: TupleId) -> Vec<TyId> {
        self.ty().tuple_elements(tuple)
    }

    fn error_ty(&self) -> TyId {
        self.ty().error_ty()
    }

    fn field_ty_with_regions(
        &self,
        adt: AdtId,
        args: SubstsId,
        regions: seal_ty::RegionList,
        def: DefId,
    ) -> Option<TyId> {
        self.ty().field_ty_with_regions(adt, args, regions, def)
    }

    fn field_ty(&self, adt: AdtId, args: SubstsId, def: DefId) -> Option<TyId> {
        self.ty().field_ty(adt, args, def)
    }

    fn variant_field_ty(
        &self,
        adt: AdtId,
        args: SubstsId,
        variant: VariantIdx,
        def: DefId,
    ) -> Option<TyId> {
        self.ty().variant_field_ty(adt, args, variant, def)
    }

    fn unsized_tail(&self, adt: AdtId, args: SubstsId) -> Option<seal_ty::UnsizedTail> {
        self.ty().unsized_tail(adt, args)
    }

    fn adt_ty_with(&self, adt: AdtId, args: SubstsId) -> TyId {
        self.ty().adt_ty_with(adt, args)
    }

    fn pointer_metadata(&self, pointee: TyId) -> seal_ty::PointerMetadata {
        self.ty().pointer_metadata(pointee)
    }

    fn is_custom_dst(&self, ty: TyId) -> bool {
        self.ty().is_custom_dst(ty)
    }

    fn concrete_definition(&self, ty: TyId) -> Option<TyId> {
        self.ty().concrete_definition(ty)
    }

    fn substs(&self, args: &[TyId]) -> SubstsId {
        self.ty().substs(args)
    }

    fn generic_substs(&self, args: &[seal_ty::GenericArg]) -> SubstsId {
        self.ty().generic_substs(args)
    }

    fn substs_args(&self, substs: SubstsId) -> Vec<seal_ty::GenericArg> {
        self.ty().substs_args(substs)
    }

    fn const_to_u64(&self, argument: seal_ty::ConstArg) -> Option<u64> {
        self.ty().const_to_u64(argument)
    }

    fn substitute_const(&self, argument: seal_ty::ConstArg, substs: SubstsId) -> seal_ty::ConstArg {
        self.ty().substitute_const(argument, substs)
    }

    fn empty_substs(&self) -> SubstsId {
        self.ty().empty_substs()
    }

    fn uint_ty(&self, uint: UintTy) -> TyId {
        self.ty().uint_ty(uint)
    }

    fn int_ty(&self, int: seal_ty::IntTy) -> TyId {
        self.ty().int_ty(int)
    }

    fn unit_ty(&self) -> TyId {
        self.ty().unit_ty()
    }

    fn str_ty(&self) -> TyId {
        self.ty().str_ty()
    }

    fn slice_ty(&self, element: TyId) -> TyId {
        self.ty().slice_ty(element)
    }

    fn raw_ptr_ty(&self, pointee: TyId) -> TyId {
        self.ty().raw_ptr_ty(pointee)
    }

    fn is_sized(&self, ty: TyId) -> bool {
        self.ty().is_sized(ty)
    }

    fn is_copy_with(&self, ty: TyId, env: &seal_ty::ParamEnv) -> bool {
        self.ty().is_copy_with(ty, env)
    }

    fn select_trait_impl(
        &self,
        trait_ref: TraitRef,
    ) -> Option<(TraitImplDef, Vec<seal_ty::GenericArg>)> {
        self.ty().select_trait_impl(trait_ref)
    }

    fn substitute(&self, ty: TyId, substs: SubstsId) -> TyId {
        self.ty().substitute(ty, substs)
    }

    fn normalize(&self, ty: TyId, env: &seal_ty::ParamEnv) -> seal_ty::Normalized {
        self.ty().normalize(ty, env)
    }

    fn erase_regions(&self, ty: TyId) -> TyId {
        self.ty().erase_regions(ty)
    }
}

impl Env for Snapshot {
    fn types(&self) -> &dyn TypeView {
        self
    }

    fn with_types(&self, ask: &mut dyn FnMut(&TyCtxt)) {
        ask(&self.ty());
    }

    fn interner(&self) -> &Interner {
        &self.interner
    }

    fn body_of(&self, def: DefId) -> Option<&Body> {
        self.bodies.get(&def).map(AsRef::as_ref)
    }

    fn definition(&self, def: DefId) -> DefinitionFacts {
        let data = self.definitions.get(def);
        DefinitionFacts {
            span: data.span,
            name: data.name,
            parent: data.parent,
        }
    }

    fn host_function(&self, def: DefId) -> Option<&HostFunction> {
        self.hosts.get(&def)
    }

    fn extern_function(&self, def: DefId) -> Option<&ExternFunction> {
        self.externs.get(&def)
    }

    fn closure_for_adt(&self, adt: AdtId) -> Option<DefId> {
        self.closures.get(&adt).copied()
    }

    fn trait_definition(&self, trait_def: DefId) -> Option<TraitDef> {
        self.ty().trait_def(trait_def)
    }

    fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    fn variant(&self, def: DefId, name: Symbol) -> Option<VariantIdx> {
        self.variants.get(&(def, name)).copied()
    }
}
