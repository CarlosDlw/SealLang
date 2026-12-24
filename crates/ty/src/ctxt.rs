//! Type interning, construction, and the memory-model queries.

use std::fmt;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use seal_def::DefId;
use seal_hash::{FxHashMap, FxHashSet};
use seal_index::IndexVec;
use seal_symbol::Symbol;
use seal_target::CAbiProperties;

use crate::TemplateUnifier;
use crate::adt::{AdtDef, AdtKind, FieldDef, VariantDef};
use crate::const_arg::{ConstArg, GenericArg};
use crate::copy::CopyImpls;
use crate::drop::DropImpls;
use crate::fn_ptr::FnPtrDef;
use crate::fn_sig::FnSigDef;
use crate::generics::{
    AssocConstDef, AssocTypeDef, Bound, ConstParam, GenericParamDef, Generics, ParamEnv, ParamTy,
    Sizedness, TraitDef, TraitImplDef, TraitRef,
};
use crate::id::{
    AdtId, BindingsId, ConstParamId, FnPtrId, FnSigId, InferTyId, ParamTyId, SubstsId, TupleId,
    TyId, VariantIdx,
};
use crate::kind::{FloatTy, IntTy, RawPtrKind, RefKind, TyKind, UintTy};
use crate::metadata::PointerMetadata;
use crate::region::{RegionKind, RegionList};

/// The trailing unsized field of a legal custom dynamically sized struct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnsizedTail {
    /// The field's index in declaration order.
    pub field_index: usize,
    /// The field's instantiated type.
    pub field_ty: TyId,
}

/// The outer constructor of an impl target or trait goal.
///
/// Two types can only be equal when their heads are equal, so grouping impls
/// by trait and head rejects every non-candidate before structural matching.
/// A blanket impl has a parameter head and is kept in a separate list, because
/// it may apply to a goal with any head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImplHead {
    /// A struct or enum.
    Adt(AdtId),
    /// A signed integer.
    Int(IntTy),
    /// An unsigned integer.
    Uint(UintTy),
    /// A floating-point number.
    Float(FloatTy),
    /// `bool`.
    Bool,
    /// `char`.
    Char,
    /// `str`.
    Str,
    /// `()`.
    Unit,
    /// The never type.
    Never,
    /// A shared or exclusive reference.
    Ref(RefKind),
    /// A read-only or writable raw pointer.
    RawPtr(RawPtrKind),
    /// An array, independent of its length.
    Array,
    /// A slice.
    Slice,
    /// A trait object.
    Dyn,
    /// An associated-type projection.
    ///
    /// No implementation can name a projection as its self type, but the head is
    /// part of the closed set so a goal is never routed to an unrelated bucket.
    Projection,
    /// A tuple with the given arity.
    Tuple(usize),
    /// A declared type parameter, which makes the impl a blanket one.
    Param,
    /// An unresolved inference variable.
    Infer,
    /// The error recovery type.
    Error,
    /// An opaque type.
    Opaque,
    /// A C function signature.
    FnSig,
    /// A Seal function pointer.
    FnPtr,
}

impl TyCtxt {
    fn impl_head(&self, ty: TyId) -> ImplHead {
        match self.kind(ty) {
            TyKind::Adt { adt, .. } => ImplHead::Adt(adt),
            TyKind::Int(int) => ImplHead::Int(int),
            TyKind::Uint(uint) => ImplHead::Uint(uint),
            TyKind::Float(float) => ImplHead::Float(float),
            TyKind::Bool => ImplHead::Bool,
            TyKind::Char => ImplHead::Char,
            TyKind::Str => ImplHead::Str,
            TyKind::Unit => ImplHead::Unit,
            TyKind::Never => ImplHead::Never,
            TyKind::Ref { kind, .. } => ImplHead::Ref(kind),
            TyKind::RawPtr { kind, .. } => ImplHead::RawPtr(kind),
            TyKind::Array { .. } => ImplHead::Array,
            TyKind::Slice { .. } => ImplHead::Slice,
            TyKind::Dyn { .. } => ImplHead::Dyn,
            TyKind::Projection { .. } => ImplHead::Projection,
            TyKind::Opaque { .. } => ImplHead::Opaque,
            TyKind::FnSig(_) => ImplHead::FnSig,
            TyKind::FnPtr(_) => ImplHead::FnPtr,
            TyKind::Tuple(tuple) => ImplHead::Tuple(self.tuple_elements(tuple).len()),
            TyKind::Param(_) => ImplHead::Param,
            TyKind::Infer(_) => ImplHead::Infer,
            TyKind::Error => ImplHead::Error,
        }
    }
}

/// A value shared by threads through a read-write lock.
///
/// The context's caches take `&self` and may write on a miss. A `RefCell` is
/// cheaper when one thread owns the context, but parallel body checking reads
/// the same type context from every worker, so the caches use a read-write
/// lock. Read guards are released before any call that can write, preserving
/// the no-borrow-across-calls invariant the caches were built with.
#[derive(Debug, Default)]
struct Shared<T>(RwLock<T>);

impl<T> Shared<T> {
    fn borrow(&self) -> RwLockReadGuard<'_, T> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn borrow_mut(&self) -> RwLockWriteGuard<'_, T> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(RwLock::new(self.borrow().clone()))
    }
}

/// A copyable counter shared by threads.
///
/// The counters are read and written only during lowering and setup, so a
/// short read-write lock keeps the atomic update simple for values that are not
/// primitive atomics, such as an optional definition ID.
#[derive(Debug, Default)]
struct SharedCell<T>(RwLock<T>);

impl<T: Copy> SharedCell<T> {
    fn get(&self) -> T {
        *self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, value: T) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = value;
    }

    fn take_update<R>(&self, update: impl FnOnce(&mut T) -> R) -> R {
        let mut value = self.0.write().unwrap_or_else(PoisonError::into_inner);
        update(&mut value)
    }
}

impl<T: Copy + fmt::Debug> Clone for SharedCell<T> {
    fn clone(&self) -> Self {
        Self(RwLock::new(self.get()))
    }
}

/// Interns types and answers structural queries about them.
///
/// Interning makes type equality a single integer comparison: two types are the
/// same if and only if their [`TyId`]s are equal. Every constructor goes through
/// [`TyCtxt::intern`], so the arena never holds two equal kinds.
///
/// Interners take `&self` because a phase that only borrows the context (the
/// checker, which creates `*T` while typing `&place`) must still be able to
/// produce canonical IDs. The cells are single-threaded and no borrow is held
/// across a call, so the interior mutability is unobservable to callers.
#[derive(Clone, Debug, Default)]
pub struct TyCtxt {
    kinds: Shared<IndexVec<TyId, TyKind>>,
    interner: Shared<FxHashMap<TyKind, TyId>>,
    adts: Shared<IndexVec<AdtId, AdtDef>>,
    /// The next inferred region index.
    ///
    /// Two inferred references in one body are different regions even when their
    /// types erase to the same [`TyId`], so allocation cannot be derived from
    /// interning. The counter is per context and monotonic.
    region_counter: SharedCell<u32>,
    /// The aggregate reserved for each declaration, so lowering a new HIR into
    /// a reused arena keeps the `AdtId` that cached types already name.
    adt_by_def: Shared<FxHashMap<DefId, AdtId>>,
    /// Whether the arena is being reused for a recomputation of one HIR unit.
    ///
    /// Only that mode may return an existing aggregate for a declaration. A
    /// fresh context, and every unit test that builds one, must reserve a new
    /// slot even when two declarations happen to share a test-local `DefId`.
    reuse_adt_defs: SharedCell<bool>,
    /// The aggregate installed for the compiler-provided `ControlFlow` enum.
    ///
    /// Lowering installs the enum into every HIR and records it here so a
    /// consumer can construct `ControlFlow<B, C>` without knowing the enum's
    /// declaration ID. A missing value means the HIR was built without its
    /// built-ins, which is an internal invariant violation.
    control_flow_adt: SharedCell<Option<AdtId>>,
    /// The compiler-provided `Try` and `FromResidual` declarations.
    ///
    /// They are recorded during built-in installation so trait references can
    /// be built without threading the HIR's protocol table through every type
    /// constructor.
    try_trait: SharedCell<Option<DefId>>,
    from_residual_trait: SharedCell<Option<DefId>>,
    tuples: Shared<IndexVec<TupleId, Vec<TyId>>>,
    tuple_interner: Shared<FxHashMap<Vec<TyId>, TupleId>>,
    fn_sigs: Shared<IndexVec<FnSigId, FnSigDef>>,
    fn_sig_interner: Shared<FxHashMap<FnSigDef, FnSigId>>,
    fn_ptrs: Shared<IndexVec<FnPtrId, FnPtrDef>>,
    fn_ptr_interner: Shared<FxHashMap<FnPtrDef, FnPtrId>>,
    params: Shared<IndexVec<ParamTyId, ParamTy>>,
    param_interner: Shared<FxHashMap<ParamTy, ParamTyId>>,
    const_params: Shared<IndexVec<ConstParamId, ConstParam>>,
    const_param_interner: Shared<FxHashMap<ConstParam, ConstParamId>>,
    /// The final `Sized` state of each declared parameter.
    ///
    /// A parameter absent from this map is `Sized`, preserving the behavior of
    /// every caller that creates a parameter directly in a unit test.
    param_sizedness: Shared<FxHashMap<ParamTyId, Sizedness>>,
    substs_arena: Shared<IndexVec<SubstsId, Vec<GenericArg>>>,
    substs_interner: Shared<FxHashMap<Vec<GenericArg>, SubstsId>>,
    /// Canonical region lists, one per written aggregate or object instance.
    ///
    /// Entry zero is reserved for [`RegionList::EMPTY`], so every type with no
    /// region shares one handle and erasure always lands on it.
    region_lists: Shared<IndexVec<RegionList, Vec<RegionKind>>>,
    region_list_interner: Shared<FxHashMap<Vec<RegionKind>, RegionList>>,
    /// Canonical associated-type binding lists.
    ///
    /// Entry zero is reserved for [`BindingsId::EMPTY`]; every other list is
    /// sorted by the associated type's definition before interning. A lookup is
    /// a single map probe, so a trait reference stays `Copy`.
    bindings_arena: Shared<IndexVec<BindingsId, Vec<(DefId, TyId)>>>,
    bindings_interner: Shared<FxHashMap<Vec<(DefId, TyId)>, BindingsId>>,
    /// The trait and declaration of every associated type, keyed by its item.
    ///
    /// A projection names only the declaration, while selection needs the trait
    /// that declares it; registering both during lowering keeps the answer a
    /// map probe instead of a scan over every trait.
    assoc_types: Shared<FxHashMap<DefId, (DefId, AssocTypeDef)>>,
    /// The trait and declaration of every associated constant, keyed by its
    /// item.
    ///
    /// A read names the declaration while the definition it evaluates belongs to
    /// an implementation, so both answers are kept next to each other. A
    /// required declaration has no HIR body, and this record is therefore the
    /// only place its declared type is available to type checking.
    assoc_consts: Shared<FxHashMap<DefId, (DefId, AssocConstDef)>>,
    generics: Shared<FxHashMap<DefId, Generics>>,
    param_envs: Shared<FxHashMap<DefId, ParamEnv>>,
    /// Evaluated closed type-level const expressions, keyed by their anonymous
    /// body and concrete arguments.
    ///
    /// The evaluator runs in the checker and monomorphization, but layout,
    /// validation, code generation, and frozen snapshots substitute field
    /// templates without an evaluator. Recording each closed result here lets
    /// later substitutions read the concrete value instead of the symbolic
    /// expression.
    const_eval_cache: Shared<FxHashMap<(DefId, SubstsId), ConstArg>>,
    trait_defs: Shared<FxHashMap<DefId, TraitDef>>,
    trait_impls: Shared<Vec<TraitImplDef>>,
    trait_impl_index: Shared<FxHashMap<(DefId, ImplHead), Vec<usize>>>,
    blanket_trait_impls: Shared<Vec<usize>>,
    /// The `impl Copy` declaration of every aggregate that opted in.
    ///
    /// Lowering fills this after validating the implementation; see
    /// [`crate::copy`]. A query on a type never observes a half-filled registry,
    /// because lowering finishes before type checking starts.
    copy_impls: Shared<CopyImpls>,
    /// Whether each checked closure environment is `Copy`.
    ///
    /// A closure has no user `impl Copy`; type checking records the answer from
    /// the capture storage so later phases (MIR moves, generic `Copy` bounds)
    /// query one source of truth. A missing entry is conservatively not `Copy`.
    closure_copy: Shared<FxHashMap<AdtId, bool>>,
    /// The `impl Drop` destructor of every aggregate that declares one.
    ///
    /// Lowering fills this after validating the implementation; see
    /// [`crate::drop`]. A query on a type never observes a half-filled registry,
    /// because lowering finishes before type checking starts.
    drop_impls: Shared<DropImpls>,
    /// The C ABI facts used to resolve the C scalar type names.
    c_abi: CAbiProperties,
    /// The target pointer width in bits, or `None` for the default width.
    ///
    /// Only `isize` and `usize` depend on this value. Compiler phases that
    /// lower or evaluate a value for a real target install the target's width;
    /// `None` preserves the 64-bit default used by tests and tools that do
    /// not select a target.
    pointer_width: Option<u8>,
    /// Source-like spelling of each lowered type-level const expression.
    ///
    /// The spelling is diagnostic metadata only: it never takes part in type
    /// identity, equality, or hashing. Types remain interned by their
    /// structural definition and arguments.
    const_expr_texts: Shared<FxHashMap<DefId, String>>,
    /// Const expression bodies whose return type is supplied later by type
    /// checking, because the expression is an explicit const argument on a
    /// method call and the selected method's parameter type is not known while
    /// lowering the body.
    deferred_const_bodies: Shared<FxHashSet<DefId>>,
    /// The return type resolved for each deferred const expression body.
    deferred_const_rets: Shared<FxHashMap<DefId, TyId>>,
    /// The normalized declared return type of each body, recorded by type
    /// checking after const expressions in signatures are evaluated.
    ///
    /// Later phases read the declared type through [`seal_hir::Hir`] instead of
    /// repeating the evaluator, so a constant or static whose type contains a
    /// const expression reaches layout, evaluation, and code generation with a
    /// concrete type.
    normalized_declared_rets: Shared<FxHashMap<DefId, TyId>>,
}

impl TyCtxt {
    /// Creates an empty context for the default C ABI.
    ///
    /// The default describes the LP64 Unix ABI. Compiler phases that resolve
    /// the C scalar names for a real target use [`TyCtxt::with_c_abi`].
    pub fn new() -> Self {
        Self::with_c_abi(CAbiProperties::default())
    }

    /// Creates an empty context whose C scalar names resolve for `c_abi`.
    pub fn with_c_abi(c_abi: CAbiProperties) -> Self {
        Self {
            c_abi,
            ..Self::default()
        }
    }

    /// Creates an empty context for `c_abi` and a target pointer width.
    ///
    /// `pointer_width` is the width of `isize` and `usize` in bits. It must be
    /// 32 or 64, the widths the target layer accepts; the constructor rejects
    /// any other value so a literal range check can never shift by an
    /// unsupported width.
    ///
    /// # Panics
    ///
    /// Panics if `pointer_width` is not 32 or 64.
    pub fn with_c_abi_and_pointer_width(c_abi: CAbiProperties, pointer_width: u8) -> Self {
        assert!(
            matches!(pointer_width, 32 | 64),
            "unsupported pointer width `{pointer_width}`"
        );
        Self {
            c_abi,
            pointer_width: Some(pointer_width),
            ..Self::default()
        }
    }

    /// Returns the C ABI facts used to resolve the C scalar names.
    #[inline]
    pub fn c_abi(&self) -> CAbiProperties {
        self.c_abi
    }

    /// Returns the width of `isize` and `usize` in bits.
    #[inline]
    pub fn pointer_width(&self) -> u8 {
        self.pointer_width.unwrap_or(64)
    }

    /// Records the source-like spelling of a type-level const expression.
    pub fn set_const_expr_text(&self, def: DefId, text: String) {
        self.const_expr_texts.borrow_mut().insert(def, text);
    }

    /// Returns the source-like spelling of a type-level const expression.
    pub fn const_expr_text(&self, def: DefId) -> Option<String> {
        self.const_expr_texts.borrow().get(&def).cloned()
    }

    /// Marks a const expression body as waiting for its return type.
    pub fn mark_deferred_const_body(&self, def: DefId) {
        self.deferred_const_bodies.borrow_mut().insert(def);
    }

    /// Returns whether `def` is a const expression body waiting for its
    /// return type from method resolution.
    pub fn is_deferred_const_body(&self, def: DefId) -> bool {
        self.deferred_const_bodies.borrow().contains(&def)
    }

    /// Resolves a deferred const expression body to `ty` and makes the type
    /// visible to every later consumer of the body.
    pub fn resolve_deferred_const_body(&self, def: DefId, ty: TyId) {
        self.deferred_const_bodies.borrow_mut().remove(&def);
        self.deferred_const_rets.borrow_mut().insert(def, ty);
    }

    /// Returns the resolved return type of a deferred const expression body.
    pub fn deferred_const_ret(&self, def: DefId) -> Option<TyId> {
        self.deferred_const_rets.borrow().get(&def).copied()
    }

    /// Records the normalized declared return type of one checked body.
    pub fn record_declared_ret(&self, def: DefId, ty: TyId) {
        self.normalized_declared_rets.borrow_mut().insert(def, ty);
    }

    /// Returns the normalized declared return type of a checked body.
    pub fn declared_ret(&self, def: DefId) -> Option<TyId> {
        self.normalized_declared_rets.borrow().get(&def).copied()
    }

    /// Returns the recorded value of one closed type-level const expression.
    pub fn cached_const_eval(&self, def: DefId, args: SubstsId) -> Option<ConstArg> {
        self.const_eval_cache.borrow().get(&(def, args)).copied()
    }

    /// Records the result of evaluating one closed type-level const expression.
    pub fn cache_const_eval(&self, def: DefId, args: SubstsId, value: ConstArg) {
        self.const_eval_cache
            .borrow_mut()
            .insert((def, args), value);
    }

    /// Clears the declaration registries of a previous HIR unit while keeping
    /// the interned type arena.
    ///
    /// A persistent session reuses one arena for a unit so cached `TyId`s stay
    /// valid after a body edit. The declaration maps are keyed by [`DefId`] and
    /// must be rebuilt for the new HIR; leaving them in place would answer a
    /// lookup with a declaration from the previous lowering.
    pub fn reset_hir_registries(&self) {
        self.reuse_adt_defs.set(true);
        self.const_expr_texts.borrow_mut().clear();
        self.const_eval_cache.borrow_mut().clear();
        self.deferred_const_bodies.borrow_mut().clear();
        self.deferred_const_rets.borrow_mut().clear();
        self.normalized_declared_rets.borrow_mut().clear();
        self.generics.borrow_mut().clear();
        self.param_envs.borrow_mut().clear();
        self.trait_defs.borrow_mut().clear();
        self.assoc_types.borrow_mut().clear();
        self.assoc_consts.borrow_mut().clear();
        *self.trait_impls.borrow_mut() = Vec::new();
        self.trait_impl_index.borrow_mut().clear();
        *self.blanket_trait_impls.borrow_mut() = Vec::new();
        *self.copy_impls.borrow_mut() = CopyImpls::default();
        self.closure_copy.borrow_mut().clear();
        *self.drop_impls.borrow_mut() = DropImpls::default();
        self.control_flow_adt.set(None);
        self.try_trait.set(None);
        self.from_residual_trait.set(None);
    }

    /// Interns `kind` and returns its canonical ID.
    pub fn intern(&self, kind: TyKind) -> TyId {
        let mut interner = self.interner.borrow_mut();
        if let Some(&id) = interner.get(&kind) {
            return id;
        }
        let id = self.kinds.borrow_mut().push(kind);
        interner.insert(kind, id);
        id
    }

    /// Selects the unique implementation whose header unifies with `trait_ref`.
    ///
    /// Returns the implementation and its own arguments, resolved from the
    /// unification: `impl<T> Trait for Vec<T>` matched against `Trait for Vec<u8>`
    /// answers `[u8]`. Returns `None` when nothing matches, when more than one
    /// implementation matches, or when a parameter is not determined by the
    /// header; coherence rejects the middle case before any phase asks.
    ///
    /// The selection is a property of the type context alone, so the interpreter
    /// can ask it of a frozen copy of the tables it was handed, without the HIR
    /// that built them.
    pub fn select_trait_impl(
        &self,
        trait_ref: TraitRef,
    ) -> Option<(TraitImplDef, Vec<GenericArg>)> {
        let arguments = self.substs_args(trait_ref.args);
        let implementations = self.trait_impls.borrow();
        let mut selected = None;
        let mut ambiguous_bounds = false;
        let env = ParamEnv::new();
        let mut cache = FxHashMap::default();
        for implementation in implementations.iter() {
            if implementation.trait_ref.trait_def != trait_ref.trait_def {
                continue;
            }
            let mut unifier = TemplateUnifier::new(self);
            if !unifier.unify(implementation.trait_ref.self_ty, trait_ref.self_ty) {
                continue;
            }
            let pattern = self.substs_args(implementation.trait_ref.args);
            if pattern.len() != arguments.len()
                || !pattern
                    .into_iter()
                    .zip(arguments.iter().copied())
                    .all(|(pattern, argument)| match (pattern, argument) {
                        (GenericArg::Type(pattern), GenericArg::Type(argument)) => {
                            unifier.unify(pattern, argument)
                        }
                        (GenericArg::Const(pattern), GenericArg::Const(argument)) => {
                            self.unify_const_public(&mut unifier, pattern, argument)
                        }
                        (GenericArg::Type(_), GenericArg::Const(_))
                        | (GenericArg::Const(_), GenericArg::Type(_)) => false,
                    })
            {
                continue;
            }
            let matched = unifier.into_match();
            let mut impl_arguments = Vec::with_capacity(implementation.generics.params.len());
            let mut complete = true;
            for parameter in &implementation.generics.params {
                match parameter.kind {
                    crate::GenericParamKind::Type(param) => {
                        match matched.left().get(&param).copied() {
                            Some(argument) => impl_arguments.push(GenericArg::Type(argument)),
                            None => {
                                complete = false;
                                break;
                            }
                        }
                    }
                    crate::GenericParamKind::Const { param, .. } => {
                        match matched.left_consts().get(&param).copied() {
                            Some(argument) => impl_arguments.push(GenericArg::Const(argument)),
                            None => {
                                complete = false;
                                break;
                            }
                        }
                    }
                }
            }
            if !complete {
                return None;
            }
            let bounds = crate::trait_solver::Solver::new(self, &env, None, &mut cache)
                .check_impl_bounds(implementation.def, matched.left(), matched.left_consts(), 0);
            match bounds {
                crate::trait_solver::Proof::Proven => {}
                crate::trait_solver::Proof::Missing => continue,
                crate::trait_solver::Proof::Ambiguous | crate::trait_solver::Proof::Recursive => {
                    ambiguous_bounds = true;
                    continue;
                }
            }
            if selected.is_some() || ambiguous_bounds {
                return None;
            }
            selected = Some((implementation.clone(), impl_arguments));
        }
        selected
    }

    fn unify_const_public(
        &self,
        unifier: &mut TemplateUnifier<'_>,
        left: ConstArg,
        right: ConstArg,
    ) -> bool {
        let _ = self;
        unifier.unify_const_args(left, right)
    }

    /// Returns the kind of `ty`.
    ///
    /// # Panics
    ///
    /// Panics if `ty` did not come from this context. IDs from another context
    /// are a programming error, not user input.
    pub fn kind(&self, ty: TyId) -> TyKind {
        self.kinds.borrow()[ty]
    }

    /// Looks up the canonical ID of an already interned kind.
    ///
    /// Returns `None` if `kind` was never interned.
    pub fn lookup(&self, kind: TyKind) -> Option<TyId> {
        self.interner.borrow().get(&kind).copied()
    }

    /// Interns a declared type parameter and returns its canonical ID.
    ///
    /// The key includes the parameter's definition, owner, flattened index, and
    /// name. Lowering must not create two different names for the same owner and
    /// index; doing so is an internal invariant violation.
    pub fn push_param(&self, def: DefId, owner: DefId, index: u32, name: Symbol) -> ParamTyId {
        let data = ParamTy {
            def,
            owner,
            index,
            name,
        };
        let mut interner = self.param_interner.borrow_mut();
        if let Some(&id) = interner.get(&data) {
            return id;
        }
        let id = self.params.borrow_mut().push(data);
        interner.insert(data, id);
        id
    }

    /// Records the final `Sized` state of a declared parameter.
    ///
    /// Lowering calls this once after inline and `where` bounds are merged. A
    /// later call replaces the state, which lets a test construct one parameter
    /// and then exercise both answers.
    pub fn set_param_sizedness(&self, param: ParamTyId, sizedness: Sizedness) {
        self.param_sizedness.borrow_mut().insert(param, sizedness);
    }

    /// Returns the final `Sized` state of a declared parameter.
    ///
    /// The default is [`Sizedness::Sized`], so parameters created before the
    /// bound pass or directly by a unit test keep the historical answer.
    pub fn param_sizedness(&self, param: ParamTyId) -> Sizedness {
        self.param_sizedness
            .borrow()
            .get(&param)
            .copied()
            .unwrap_or(Sizedness::Sized)
    }

    /// Returns the declaration data of a type parameter.
    pub fn param_data(&self, param: ParamTyId) -> ParamTy {
        self.params.borrow()[param]
    }

    /// Interns a declared const parameter and returns its canonical ID.
    pub fn push_const_param(
        &self,
        def: DefId,
        owner: DefId,
        index: u32,
        name: Symbol,
        ty: TyId,
    ) -> ConstParamId {
        let data = ConstParam {
            def,
            owner,
            index,
            name,
            ty,
        };
        let mut interner = self.const_param_interner.borrow_mut();
        if let Some(&id) = interner.get(&data) {
            return id;
        }
        let id = self.const_params.borrow_mut().push(data);
        interner.insert(data, id);
        id
    }

    /// Returns the declaration data of a const parameter.
    pub fn const_param_data(&self, param: ConstParamId) -> ConstParam {
        self.const_params.borrow()[param]
    }

    /// Replaces the declared scalar type of a const parameter.
    ///
    /// Lowering registers every generic parameter before module type names are
    /// complete, because declarations are collected by item kind. A const
    /// parameter's scalar type may name a type alias collected later, so it is
    /// lowered once module scopes are filled and patched here. Both the
    /// parameter data and the generic declaration that names it are updated,
    /// keeping their identities and interning keys consistent.
    pub fn set_const_param_type(&self, param: ConstParamId, ty: TyId) {
        let previous = self.const_params.borrow()[param];
        if previous.ty == ty {
            return;
        }
        {
            let mut interner = self.const_param_interner.borrow_mut();
            let mut params = self.const_params.borrow_mut();
            let mut updated = previous;
            interner.remove(&previous);
            updated.ty = ty;
            params[param] = updated;
            interner.insert(updated, param);
        }
        let mut generics = self.generics.borrow_mut();
        for declaration in generics.values_mut() {
            for parameter in &mut declaration.params {
                if let crate::generics::GenericParamKind::Const {
                    param: declared,
                    ty: declared_ty,
                } = &mut parameter.kind
                    && *declared == param
                {
                    *declared_ty = ty;
                }
            }
        }
    }

    /// Returns the scalar argument for a concrete unsigned length.
    pub fn usize_const(&self, length: u64) -> ConstArg {
        ConstArg::int(self.uint_ty(UintTy::Usize), length as u128)
    }

    /// Resolves a const argument to a runtime length, when it is concrete.
    pub fn const_to_u64(&self, argument: ConstArg) -> Option<u64> {
        argument.as_u64()
    }

    /// Returns how a pointer to `pointee` carries its metadata.
    ///
    /// The pointee's `Sized` answer is not enough: opaque types and C function
    /// signatures are unsized but have thin pointers. A relaxed parameter has
    /// no fixed metadata until monomorphization substitutes its argument.
    pub fn pointer_metadata(&self, pointee: TyId) -> PointerMetadata {
        match self.kind(pointee) {
            TyKind::Str | TyKind::Slice { .. } => PointerMetadata::Length,
            TyKind::Dyn { .. } => PointerMetadata::Vtable,
            TyKind::Opaque { .. } | TyKind::FnSig(_) | TyKind::Error => PointerMetadata::Thin,
            TyKind::Infer(_) => PointerMetadata::Unknown,
            TyKind::Param(param) => match self.param_sizedness(param) {
                Sizedness::Sized => PointerMetadata::Thin,
                Sizedness::MaybeUnsized => PointerMetadata::Dependent(self.param_ty(param)),
            },
            TyKind::Projection { assoc, .. } => match self.concrete_projection(pointee) {
                Some(definition) => self.pointer_metadata(definition),
                None => match self.assoc_type_sizedness(assoc) {
                    Sizedness::Sized => PointerMetadata::Thin,
                    Sizedness::MaybeUnsized => PointerMetadata::Dependent(pointee),
                },
            },
            TyKind::Adt { adt, args, .. } => match self.unsized_tail(adt, args) {
                Some(tail) => self.pointer_metadata(tail.field_ty),
                None if self.is_sized(pointee) => PointerMetadata::Thin,
                None => PointerMetadata::Unknown,
            },
            _ if self.is_sized(pointee) => PointerMetadata::Thin,
            _ => PointerMetadata::Unknown,
        }
    }

    /// Returns the legal trailing unsized field of `adt`, if it has one.
    ///
    /// The result is `Some` only for a Rust-representation struct with at
    /// least one field whose last field is a legal unsized tail and whose
    /// earlier fields are all sized. The tail is substituted with `args`.
    pub fn unsized_tail(&self, adt: AdtId, args: SubstsId) -> Option<UnsizedTail> {
        self.unsized_tail_inner(adt, args, &mut FxHashSet::default())
    }

    fn unsized_tail_inner(
        &self,
        adt: AdtId,
        args: SubstsId,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> Option<UnsizedTail> {
        let definition = self.adt(adt);
        if !definition.is_struct() || definition.is_c_repr() || definition.fields.is_empty() {
            return None;
        }
        let key = (adt, args);
        if !visiting.insert(key) {
            return None;
        }
        let tail_index = definition.fields.len() - 1;
        let tail_ty = self.substitute(definition.fields[tail_index].ty, args);
        // A tail written as an associated type is the type this instance chose,
        // so every consumer of the tail sees the definition, not the projection.
        let tail_ty = self.concrete_projection(tail_ty).unwrap_or(tail_ty);
        let prefix_sized = definition.fields[..tail_index].iter().all(|field| {
            let field_ty = self.substitute(field.ty, args);
            self.is_sized_inner(field_ty, &mut FxHashSet::default())
        });
        let legal_tail = self.is_legal_tail_inner(tail_ty, visiting);
        visiting.remove(&key);
        (prefix_sized && legal_tail).then_some(UnsizedTail {
            field_index: tail_index,
            field_ty: tail_ty,
        })
    }

    /// Returns whether `ty` can legally be the trailing field of a struct.
    ///
    /// The set is closed: `str`, a slice of a sized element, a trait object,
    /// a `?Sized` parameter, or another legal custom DST. Opaque types and C
    /// signatures are unsized but thin, so they cannot carry a tail word.
    pub fn is_legal_tail(&self, ty: TyId) -> bool {
        self.is_legal_tail_inner(ty, &mut FxHashSet::default())
    }

    fn is_legal_tail_inner(&self, ty: TyId, visiting: &mut FxHashSet<(AdtId, SubstsId)>) -> bool {
        match self.kind(ty) {
            TyKind::Str | TyKind::Dyn { .. } => true,
            TyKind::Slice { element } => self.is_sized_inner(element, &mut FxHashSet::default()),
            TyKind::Param(param) => self.param_sizedness(param) == Sizedness::MaybeUnsized,
            TyKind::Projection { assoc, .. } => match self.concrete_projection(ty) {
                Some(definition) => self.is_legal_tail_inner(definition, visiting),
                None => self.assoc_type_sizedness(assoc) == Sizedness::MaybeUnsized,
            },
            TyKind::Adt { adt, args, .. } => self.unsized_tail_inner(adt, args, visiting).is_some(),
            _ => false,
        }
    }

    /// Returns whether `ty` is a legal custom dynamically sized struct.
    pub fn is_custom_dst(&self, ty: TyId) -> bool {
        matches!(
            self.kind(ty),
            TyKind::Adt { adt, args, .. } if self.unsized_tail(adt, args).is_some()
        )
    }

    /// Returns whether a safe reference to `pointee` has a representable
    /// layout once substitution is complete.
    ///
    /// Sized types, `str`, slices, and trait objects are representable. A type
    /// parameter is accepted because its concrete argument is not known yet;
    /// monomorphization checks the substituted pointee again. Opaque types,
    /// C signatures, `Never`, the error type, and unresolved inference have no
    /// reference representation.
    pub fn reference_pointee_supported(&self, pointee: TyId) -> bool {
        match self.kind(pointee) {
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Param(_)
            | TyKind::Projection { .. } => true,
            TyKind::Adt { adt, args, .. } if self.unsized_tail(adt, args).is_some() => true,
            TyKind::Opaque { .. }
            | TyKind::FnSig(_)
            | TyKind::Never
            | TyKind::Error
            | TyKind::Infer(_) => false,
            _ => self.is_sized(pointee),
        }
    }

    /// Returns the type standing for a declared parameter.
    pub fn param_ty(&self, param: ParamTyId) -> TyId {
        self.intern(TyKind::Param(param))
    }

    /// Returns the number of declared parameters interned so far.
    pub fn param_len(&self) -> usize {
        self.params.borrow().len()
    }

    /// Interns an ordered list of type arguments as a type-only substitution.
    ///
    /// The empty list is canonical and is shared by every non-generic use.
    pub fn substs(&self, args: &[TyId]) -> SubstsId {
        let generic: Vec<GenericArg> = args.iter().copied().map(GenericArg::Type).collect();
        self.generic_substs(&generic)
    }

    /// Interns an ordered list of mixed type and const arguments.
    pub fn generic_substs(&self, args: &[GenericArg]) -> SubstsId {
        let mut interner = self.substs_interner.borrow_mut();
        if let Some(&id) = interner.get(args) {
            return id;
        }
        let id = self.substs_arena.borrow_mut().push(args.to_vec());
        interner.insert(args.to_vec(), id);
        id
    }

    /// Allocates a fresh inferred region.
    ///
    /// Two calls never return the same [`RegionVid`], so the borrow checker can
    /// tell two inferred references apart even when their types erase to the
    /// same [`TyId`].
    pub fn fresh_region(&self) -> RegionKind {
        let index = self.region_counter.take_update(|counter| {
            let index = *counter;
            *counter = index + 1;
            index
        });
        RegionKind::Infer(
            crate::region::RegionVid::from_u32(index).expect("region indices fit in u32"),
        )
    }

    /// Returns the canonical empty substitution list.
    pub fn empty_substs(&self) -> SubstsId {
        self.substs(&[])
    }

    /// Returns the mixed generic arguments in `substs`, in declaration order.
    pub fn substs_args(&self, substs: SubstsId) -> Vec<GenericArg> {
        self.substs_arena.borrow()[substs].clone()
    }

    /// Returns only the type arguments in `substs`, in declaration order.
    pub fn type_args(&self, substs: SubstsId) -> Vec<TyId> {
        self.substs_args(substs)
            .into_iter()
            .filter_map(GenericArg::ty)
            .collect()
    }

    /// Returns only the const arguments in `substs`, in declaration order.
    pub fn const_args(&self, substs: SubstsId) -> Vec<ConstArg> {
        self.substs_args(substs)
            .into_iter()
            .filter_map(|argument| match argument {
                GenericArg::Const(value) => Some(value),
                GenericArg::Type(_) => None,
            })
            .collect()
    }

    /// Returns the number of type arguments in `substs`.
    pub fn substs_len(&self, substs: SubstsId) -> usize {
        self.substs_arena.borrow()[substs].len()
    }

    /// Returns the number of interned substitution lists.
    pub fn substs_len_total(&self) -> usize {
        self.substs_arena.borrow().len()
    }

    /// Interns an ordered list of regions.
    ///
    /// The empty list is canonical and shared by every non-generic aggregate, so
    /// erasing a list always lands on the same [`RegionList`].
    pub fn region_list(&self, regions: &[RegionKind]) -> RegionList {
        if regions.is_empty() {
            return RegionList::EMPTY;
        }
        let mut interner = self.region_list_interner.borrow_mut();
        if let Some(&id) = interner.get(regions) {
            return id;
        }
        let mut arena = self.region_lists.borrow_mut();
        if arena.is_empty() {
            // Reserve the canonical empty list so `RegionList::EMPTY` keeps
            // naming the first slot for the whole compilation.
            arena.push(Vec::new());
        }
        let id = arena.push(regions.to_vec());
        interner.insert(regions.to_vec(), id);
        id
    }

    /// Returns the canonical list with no regions.
    pub fn empty_region_list(&self) -> RegionList {
        RegionList::EMPTY
    }

    /// Returns the regions in `list`, in declaration order.
    pub fn region_list_items(&self, list: RegionList) -> Vec<RegionKind> {
        self.region_lists
            .borrow()
            .get(list)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns the number of regions in `list`.
    pub fn region_list_len(&self, list: RegionList) -> usize {
        self.region_lists
            .borrow()
            .get(list)
            .map(Vec::len)
            .unwrap_or(0)
    }

    /// Interns a canonical list of associated-type bindings.
    ///
    /// The list is sorted by the associated type's definition before interning,
    /// so the order entries were written in never changes the identity of a
    /// trait reference. A definition may appear at most once; lowering rejects
    /// a duplicate before this point.
    pub fn bindings(&self, entries: &[(DefId, TyId)]) -> BindingsId {
        if entries.is_empty() {
            return BindingsId::EMPTY;
        }
        let mut canonical = entries.to_vec();
        canonical.sort_unstable_by_key(|(assoc, _)| *assoc);
        debug_assert!(
            canonical.windows(2).all(|pair| pair[0].0 != pair[1].0),
            "an associated type may be bound only once"
        );
        let mut interner = self.bindings_interner.borrow_mut();
        if let Some(&id) = interner.get(&canonical) {
            return id;
        }
        let mut arena = self.bindings_arena.borrow_mut();
        if arena.is_empty() {
            // Reserve the canonical empty list so that `BindingsId::EMPTY` keeps
            // naming the first slot for the whole compilation.
            arena.push(Vec::new());
        }
        let id = arena.push(canonical.clone());
        interner.insert(canonical, id);
        id
    }

    /// Returns the canonical empty binding list.
    pub fn empty_bindings(&self) -> BindingsId {
        BindingsId::EMPTY
    }

    /// Returns the entries of `bindings`, sorted by associated-type definition.
    pub fn bindings_entries(&self, bindings: BindingsId) -> Vec<(DefId, TyId)> {
        self.bindings_arena
            .borrow()
            .get(bindings)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns the type `bindings` chooses for `assoc`, if it binds it.
    pub fn binding_of(&self, bindings: BindingsId, assoc: DefId) -> Option<TyId> {
        self.bindings_entries(bindings)
            .into_iter()
            .find_map(|(candidate, ty)| (candidate == assoc).then_some(ty))
    }

    /// Returns the number of associated types `bindings` constrains.
    pub fn bindings_len(&self, bindings: BindingsId) -> usize {
        self.bindings_entries(bindings).len()
    }

    /// Records the generic parameters declared by `generics.owner`.
    ///
    /// Lowering registers every owner before any type in its declaration is
    /// lowered, so a type path can resolve a parameter by name while the
    /// declaration is still being processed.
    pub fn insert_generics(&self, generics: Generics) {
        self.generics.borrow_mut().insert(generics.owner, generics);
    }

    /// Returns the generic parameters declared by `owner`.
    pub fn generics(&self, owner: DefId) -> Option<Generics> {
        self.generics.borrow().get(&owner).cloned()
    }

    /// Replaces one parameter's default, including with the error type after a
    /// failed declaration check.
    ///
    /// `position` is the index in `Generics::params`, so a trait's implicit
    /// `Self` occupies position zero. A missing owner or position is an
    /// internal invariant violation and leaves the table unchanged.
    pub fn set_generic_default(&self, owner: DefId, position: usize, default: GenericArg) {
        let Some(mut generics) = self.generics(owner) else {
            debug_assert!(false, "owner {owner:?} has no generic parameters");
            return;
        };
        let Some(parameter) = generics.params.get_mut(position) else {
            debug_assert!(false, "owner {owner:?} has no parameter at {position}");
            return;
        };
        parameter.default = Some(default);
        self.insert_generics(generics);
    }

    /// Returns the flattened parameters visible from `owner`, outermost first.
    ///
    /// The returned list follows the parent chain, so a method inside an impl
    /// sees the impl's parameters before its own. A trait's implicit `Self`
    /// parameter is included because it is part of the trait's parameter list.
    pub fn flattened_generics(&self, owner: DefId) -> Vec<GenericParamDef> {
        let mut chain = Vec::new();
        let mut current = Some(owner);
        while let Some(def) = current {
            let Some(generics) = self.generics(def) else {
                break;
            };
            current = generics.parent;
            chain.push(generics);
        }
        chain.reverse();
        let mut params = Vec::new();
        for generics in chain {
            params.extend(generics.params);
        }
        params
    }

    /// Records the bounds visible while checking `owner`.
    pub fn set_param_env(&self, owner: DefId, env: ParamEnv) {
        self.param_envs.borrow_mut().insert(owner, env);
    }

    /// Returns the bounds visible while checking `owner`.
    pub fn param_env(&self, owner: DefId) -> ParamEnv {
        self.param_envs
            .borrow()
            .get(&owner)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns whether `method` is excluded from dynamic dispatch because its
    /// `where` clause requires `Self: Sized`.
    ///
    /// The bound lives in the method's parameter environment, keyed by the
    /// declaring trait's implicit `Self` parameter. Such a method cannot be
    /// called through a trait object, so it takes no vtable slot and does not
    /// make the trait dyn-incompatible.
    pub fn method_requires_sized_self(&self, trait_def: DefId, method: DefId) -> bool {
        let Some(definition) = self.trait_def(trait_def) else {
            return false;
        };
        let Some(self_param) = definition
            .generics
            .params
            .iter()
            .find(|parameter| parameter.is_self)
            .and_then(GenericParamDef::ty_param)
        else {
            return false;
        };
        self.param_env(method)
            .bounds(self_param)
            .iter()
            .any(|bound| matches!(bound, Bound::Sized { relaxed: false }))
    }

    /// Records a semantic trait declaration.
    ///
    /// Every associated type the declaration carries is also registered by its
    /// own definition, so a projection can name its trait without another
    /// lookup.
    pub fn insert_trait_def(&self, definition: TraitDef) {
        for assoc_type in &definition.assoc_types {
            self.assoc_types
                .borrow_mut()
                .insert(assoc_type.def, (definition.def, assoc_type.clone()));
        }
        for assoc_const in &definition.assoc_consts {
            self.assoc_consts
                .borrow_mut()
                .insert(assoc_const.def, (definition.def, *assoc_const));
        }
        self.trait_defs
            .borrow_mut()
            .insert(definition.def, definition);
    }

    /// Returns a semantic trait declaration.
    pub fn trait_def(&self, def: DefId) -> Option<TraitDef> {
        self.trait_defs.borrow().get(&def).cloned()
    }

    /// Returns the declaration of an associated type, by its own definition.
    pub fn assoc_type_def(&self, assoc: DefId) -> Option<AssocTypeDef> {
        self.assoc_types
            .borrow()
            .get(&assoc)
            .map(|(_, declaration)| declaration.clone())
    }

    /// Returns the declaration of an associated constant, by its own definition.
    pub fn assoc_const_def(&self, constant: DefId) -> Option<AssocConstDef> {
        self.assoc_consts
            .borrow()
            .get(&constant)
            .map(|(_, declaration)| *declaration)
    }

    /// Returns the trait that declares the associated constant `constant`.
    pub fn assoc_const_trait(&self, constant: DefId) -> Option<DefId> {
        self.assoc_consts
            .borrow()
            .get(&constant)
            .map(|(trait_def, _)| *trait_def)
    }

    /// Returns the trait that declares the associated type `assoc`.
    pub fn assoc_type_trait(&self, assoc: DefId) -> Option<DefId> {
        self.assoc_types
            .borrow()
            .get(&assoc)
            .map(|(trait_def, _)| *trait_def)
    }

    /// Returns the `Sized` state the declaration of `assoc` requires.
    ///
    /// A declaration that is not registered answers `Sized`, the same default a
    /// parameter uses, so a partially lowered context never reports a type it
    /// cannot inspect as unsized.
    pub fn assoc_type_sizedness(&self, assoc: DefId) -> Sizedness {
        self.assoc_type_def(assoc)
            .map_or(Sizedness::Sized, |declaration| declaration.sizedness())
    }

    /// Records one trait implementation in declaration order.
    ///
    /// The implementation is also indexed by trait and self head, so a proof
    /// goal only considers candidates with the same outer constructor. Blanket
    /// impls have a parameter head and are kept separately, because they may
    /// apply to a goal with any head.
    pub fn push_trait_impl(&self, implementation: TraitImplDef) {
        let head = self.impl_head(implementation.trait_ref.self_ty);
        let mut implementations = self.trait_impls.borrow_mut();
        let index = implementations.len();
        if head == ImplHead::Param {
            self.blanket_trait_impls.borrow_mut().push(index);
        } else {
            self.trait_impl_index
                .borrow_mut()
                .entry((implementation.trait_ref.trait_def, head))
                .or_default()
                .push(index);
        }
        implementations.push(implementation);
    }

    /// Returns every trait implementation in declaration order.
    pub fn trait_impls(&self) -> Vec<TraitImplDef> {
        self.trait_impls.borrow().clone()
    }

    /// Returns the declaration of the first implementation whose header equals
    /// `trait_ref`.
    ///
    /// The lookup reads the type's implementation index instead of cloning every
    /// implementation, so a duplicate check during lowering does not copy the
    /// whole table once per impl block.
    pub fn trait_impl_def(&self, trait_ref: TraitRef) -> Option<DefId> {
        let implementations = self.trait_impls.borrow();
        let head = self.impl_head(trait_ref.self_ty);
        if head == ImplHead::Param {
            let blanket = self.blanket_trait_impls.borrow();
            return blanket.iter().find_map(|index| {
                let implementation = &implementations[*index];
                (implementation.trait_ref == trait_ref).then_some(implementation.def)
            });
        }
        let index = self.trait_impl_index.borrow();
        let positions = index.get(&(trait_ref.trait_def, head))?;
        positions.iter().find_map(|position| {
            let implementation = &implementations[*position];
            (implementation.trait_ref == trait_ref).then_some(implementation.def)
        })
    }

    /// Returns the registered implementation with the given declaration.
    ///
    /// The value is cloned one entry at a time, which is what a per-impl
    /// validation needs; cloning the whole table for every block is quadratic.
    pub fn trait_impl_of(&self, def: DefId) -> Option<TraitImplDef> {
        self.trait_impls
            .borrow()
            .iter()
            .find(|implementation| implementation.def == def)
            .cloned()
    }

    /// Replaces the trait reference of one registered implementation.
    ///
    /// Type checking normalizes an implementation header after declarations
    /// exist, so a closed const expression such as `Foo<{2 + 2}>` becomes the
    /// concrete argument `Foo<4>` before coherence and selection read it. The
    /// implementation keeps its declaration order and its index entry is
    /// rebuilt when the self type changes its outer constructor.
    pub fn set_trait_impl_header(&self, impl_def: DefId, trait_ref: TraitRef) {
        let mut implementations = self.trait_impls.borrow_mut();
        let Some(index) = implementations
            .iter()
            .position(|implementation| implementation.def == impl_def)
        else {
            return;
        };
        let previous = implementations[index].trait_ref;
        if previous == trait_ref {
            return;
        }
        implementations[index].trait_ref = trait_ref;
        let old_head = self.impl_head(previous.self_ty);
        let new_head = self.impl_head(trait_ref.self_ty);
        if old_head == new_head && previous.trait_def == trait_ref.trait_def {
            return;
        }
        drop(implementations);
        if old_head == ImplHead::Param {
            self.blanket_trait_impls
                .borrow_mut()
                .retain(|entry| *entry != index);
        } else if let Some(entries) = self
            .trait_impl_index
            .borrow_mut()
            .get_mut(&(previous.trait_def, old_head))
        {
            entries.retain(|entry| *entry != index);
        }
        if new_head == ImplHead::Param {
            self.blanket_trait_impls.borrow_mut().push(index);
        } else {
            self.trait_impl_index
                .borrow_mut()
                .entry((trait_ref.trait_def, new_head))
                .or_default()
                .push(index);
        }
    }

    /// Records the associated-type definitions of one implementation.
    ///
    /// Lowering registers the implementation while it collects the headers, but a
    /// definition's right-hand side names types whose semantic form is only
    /// available after every declaration is lowered. The map is therefore
    /// published in a later pass, before any body is checked.
    ///
    /// A missing implementation is an internal error: a definition can only be
    /// published for an impl that was registered first.
    pub fn set_trait_impl_assoc_types(&self, impl_def: DefId, assoc_types: Vec<(DefId, TyId)>) {
        debug_assert!(
            self.trait_impls
                .borrow()
                .iter()
                .any(|implementation| implementation.def == impl_def),
            "an associated-type map is published only for a registered impl"
        );
        for implementation in self.trait_impls.borrow_mut().iter_mut() {
            if implementation.def == impl_def {
                implementation.assoc_types = assoc_types;
                return;
            }
        }
    }

    /// Records the associated-constant definitions of one implementation.
    ///
    /// Lowering registers the implementation while it collects the headers, but
    /// a definition is only known to belong to a declaration once the trait's
    /// semantic declaration exists. The pairs are therefore published in a later
    /// pass, before any body is checked, in the trait's declaration order.
    ///
    /// A missing implementation is an internal error: a pair can only be
    /// published for an impl that was registered first.
    pub fn set_trait_impl_assoc_consts(&self, impl_def: DefId, assoc_consts: Vec<(DefId, DefId)>) {
        debug_assert!(
            self.trait_impls
                .borrow()
                .iter()
                .any(|implementation| implementation.def == impl_def),
            "an associated-constant map is published only for a registered impl"
        );
        for implementation in self.trait_impls.borrow_mut().iter_mut() {
            if implementation.def == impl_def {
                implementation.assoc_consts = assoc_consts;
                return;
            }
        }
    }

    /// Returns the impls of `trait_def` that may apply to `self_ty`.
    ///
    /// The result keeps declaration order and includes blanket impls. A head
    /// that cannot match is rejected without inspecting the impl header.
    pub fn trait_impls_for(&self, trait_def: DefId, self_ty: TyId) -> Vec<TraitImplDef> {
        let head = self.impl_head(self_ty);
        let impls = self.trait_impls.borrow();
        let index = self.trait_impl_index.borrow();
        let mut matches: Vec<usize> = index.get(&(trait_def, head)).cloned().unwrap_or_default();
        for candidate in self.blanket_trait_impls.borrow().iter() {
            if impls[*candidate].trait_ref.trait_def == trait_def {
                matches.push(*candidate);
            }
        }
        matches.sort_unstable();
        matches
            .into_iter()
            .map(|position| impls[position].clone())
            .collect()
    }

    /// Returns every impl that may apply to a self type with the head of `self_ty`.
    ///
    /// Method resolution uses this before knowing the trait: the head filters
    /// the candidates, and the method name filters the rest.
    pub fn trait_impls_matching(&self, self_ty: TyId) -> Vec<TraitImplDef> {
        let head = self.impl_head(self_ty);
        let impls = self.trait_impls.borrow();
        let index = self.trait_impl_index.borrow();
        let mut matches: Vec<usize> = Vec::new();
        for (key, indices) in index.iter() {
            if key.1 == head {
                matches.extend(indices.iter().copied());
            }
        }
        matches.extend(self.blanket_trait_impls.borrow().iter().copied());
        matches.sort_unstable();
        matches
            .into_iter()
            .map(|position| impls[position].clone())
            .collect()
    }

    /// Replaces every declared parameter in `ty` using `substs`.
    ///
    /// A parameter is replaced by the argument at its flattened index. The
    /// substitution list must cover every parameter that occurs in `ty`; an
    /// out-of-range index is an internal invariant violation, not user input.
    pub fn substitute(&self, ty: TyId, substs: SubstsId) -> TyId {
        crate::substs::substitute(self, ty, substs)
    }

    /// Replaces every declared parameter in one generic argument.
    pub fn substitute_generic_arg(&self, argument: GenericArg, substs: SubstsId) -> GenericArg {
        crate::substs::substitute_generic_arg(self, argument, substs)
    }

    /// Replaces every declared parameter in one const argument.
    pub fn substitute_const(&self, argument: ConstArg, substs: SubstsId) -> ConstArg {
        crate::substs::substitute_const(self, argument, substs)
    }

    /// Rewrites every const argument that occurs in `ty`.
    pub fn map_const_args(&self, ty: TyId, f: &mut dyn FnMut(ConstArg) -> ConstArg) -> TyId {
        crate::substs::map_const_args(self, ty, f)
    }

    /// Returns the declared type parameters that occur in `ty`, first
    /// occurrence first. Duplicate occurrences are removed.
    pub fn free_params(&self, ty: TyId) -> Vec<ParamTyId> {
        crate::substs::free_params(self, ty)
    }

    /// Returns the declared const parameters that occur in `ty`, first
    /// occurrence first. Duplicate occurrences are removed.
    pub fn free_const_params(&self, ty: TyId) -> Vec<ConstParamId> {
        crate::substs::free_const_params(self, ty)
    }

    /// Returns the declared const parameters that occur in any argument of
    /// `args`, first occurrence first. Duplicate occurrences are removed.
    pub fn free_const_params_in_args(&self, args: SubstsId) -> Vec<ConstParamId> {
        crate::substs::free_const_params_in_args(self, args)
    }

    /// Returns `true` if `ty` mentions a declared parameter.
    pub fn contains_param(&self, ty: TyId) -> bool {
        crate::substs::contains_param(self, ty)
    }

    /// Reserves an aggregate slot for `def` and returns its ID.
    ///
    /// Fields and variants are filled later, because an aggregate may refer to
    /// another one declared after it. Reserving first lets member types name the
    /// aggregate before its declaration is complete.
    pub fn push_adt(&self, def: DefId, name: Symbol, kind: AdtKind) -> AdtId {
        self.push_adt_with_repr(def, name, kind, crate::AdtRepr::Rust)
    }

    /// Reserves an aggregate slot with an explicit layout representation.
    ///
    /// `extern struct` declarations use [`AdtRepr::C`]; every other aggregate
    /// keeps the default Seal representation.
    pub fn push_adt_with_repr(
        &self,
        def: DefId,
        name: Symbol,
        kind: AdtKind,
        repr: crate::AdtRepr,
    ) -> AdtId {
        let mut by_def = self.adt_by_def.borrow_mut();
        let mut adts = self.adts.borrow_mut();
        let definition = AdtDef {
            def,
            name,
            kind,
            repr,
            generic_count: 0,
            fields: Vec::new(),
            variants: Vec::new(),
            dropless: false,
        };
        if self.reuse_adt_defs.get()
            && let Some(&adt) = by_def.get(&def)
        {
            adts[adt] = definition;
            return adt;
        }
        let adt = adts.push(definition);
        by_def.insert(def, adt);
        adt
    }

    /// Marks an aggregate as never dropped.
    ///
    /// The compiler calls this only for the canonical `core::mem::ManuallyDrop`
    /// declaration after checking that its shape is one field of its own type
    /// parameter. The flag has no effect on layout; it makes
    /// [`TyCtxt::needs_drop_with`] answer `false` before a declared destructor
    /// or a field type is consulted.
    pub fn mark_adt_dropless(&self, adt: AdtId) {
        self.adts.borrow_mut()[adt].dropless = true;
    }

    /// Returns the opaque type introduced by `def`.
    ///
    /// Opaque types are nominal: two declarations with the same name are still
    /// different types, and the built-in `c_void` is one canonical declaration.
    pub fn opaque_ty(&self, def: DefId, name: Symbol) -> TyId {
        self.intern(TyKind::Opaque { def, name })
    }

    /// Records how many type parameters an aggregate declaration takes.
    ///
    /// Lowering calls this once, when it finishes the declaration's generic
    /// list. Every later [`TyCtxt::adt_ty_with`] must match this arity.
    pub fn set_generic_count(&self, adt: AdtId, generic_count: u32) {
        self.adts.borrow_mut()[adt].generic_count = generic_count;
    }

    /// Returns the number of type parameters an aggregate declaration takes.
    pub fn adt_generic_count(&self, adt: AdtId) -> u32 {
        self.adts.borrow()[adt].generic_count
    }

    /// Sets the fields of a struct or union, in declaration order.
    ///
    /// Lowering fills the fields from the source types; type checking later
    /// publishes the normalized template once closed const expressions have
    /// been evaluated.
    pub fn fill_adt(&self, adt: AdtId, fields: Vec<FieldDef>) {
        self.adts.borrow_mut()[adt].fields = fields;
    }

    /// Sets the variants of an enum, in declaration order.
    ///
    /// Lowering fills the variants from the source declaration; type checking
    /// later publishes the normalized field templates once closed const
    /// expressions have been evaluated.
    pub fn fill_variants(&self, adt: AdtId, variants: Vec<VariantDef>) {
        self.adts.borrow_mut()[adt].variants = variants;
    }

    /// Replaces one field type, used to quarantine a recursive field more
    /// precisely than replacing the whole aggregate.
    pub fn set_field_ty(&self, adt: AdtId, index: usize, ty: TyId) {
        self.adts.borrow_mut()[adt].fields[index].ty = ty;
    }

    /// Replaces one field type of one enum variant, with the same purpose as
    /// [`TyCtxt::set_field_ty`].
    pub fn set_variant_field_ty(&self, adt: AdtId, variant: VariantIdx, index: usize, ty: TyId) {
        self.adts.borrow_mut()[adt].variants[variant.index() as usize].fields[index].ty = ty;
    }

    /// Returns a copy of the aggregate definition.
    ///
    /// Definitions are immutable once lowering finishes, so a copy keeps the
    /// borrow short without exposing the cell.
    pub fn adt(&self, adt: AdtId) -> AdtDef {
        self.adts.borrow()[adt].clone()
    }

    /// Returns the number of aggregate definitions.
    pub fn adt_len(&self) -> usize {
        self.adts.borrow().len()
    }

    /// Returns the fixed-size array type `[element; length]` with a concrete
    /// length.
    pub fn array_ty(&self, element: TyId, length: u64) -> TyId {
        self.array_ty_with(element, self.usize_const(length))
    }

    /// Returns the fixed-size array type `[element; length]` with a type-level
    /// length argument.
    pub fn array_ty_with(&self, element: TyId, length: ConstArg) -> TyId {
        self.intern(TyKind::Array { element, length })
    }

    /// Returns the element type and length of `ty` when it is an array.
    pub fn array_parts(&self, ty: TyId) -> Option<(TyId, ConstArg)> {
        match self.kind(ty) {
            TyKind::Array { element, length } => Some((element, length)),
            _ => None,
        }
    }

    /// Returns `ty` when it is an array with a concrete length.
    pub fn concrete_array_parts(&self, ty: TyId) -> Option<(TyId, u64)> {
        let (element, length) = self.array_parts(ty)?;
        Some((element, self.const_to_u64(length)?))
    }

    /// Returns the slice type `[element]`.
    pub fn slice_ty(&self, element: TyId) -> TyId {
        self.intern(TyKind::Slice { element })
    }

    /// Returns the element type of `ty` when it is a slice.
    pub fn slice_parts(&self, ty: TyId) -> Option<TyId> {
        match self.kind(ty) {
            TyKind::Slice { element } => Some(element),
            _ => None,
        }
    }

    /// Returns the trait object `dyn trait_def<args>` with no bindings.
    ///
    /// The identity is the trait declaration, its own arguments, and the
    /// associated types it selects. The trait's implicit `Self` is not part of
    /// `args`, so a known trait must receive exactly one argument fewer than its
    /// declared parameter list. An object of a trait that declares associated
    /// types must be built with [`TyCtxt::dyn_ty_with`].
    pub fn dyn_ty(&self, trait_def: DefId, args: SubstsId) -> TyId {
        self.dyn_ty_with(trait_def, args, BindingsId::EMPTY)
    }

    /// Returns the trait object `dyn trait_def<args>` with `bindings`.
    ///
    /// The object carries no written region. Use
    /// [`TyCtxt::dyn_ty_with_region`] for `dyn Trait + 'a`.
    ///
    /// # Panics
    ///
    /// Panics if `args` does not match the declaration's generic arity. This is
    /// an internal invariant: lowering rejects an arity mismatch before any
    /// semantic type is built.
    pub fn dyn_ty_with(&self, trait_def: DefId, args: SubstsId, bindings: BindingsId) -> TyId {
        self.dyn_ty_with_regions(
            trait_def,
            args,
            bindings,
            RegionList::EMPTY,
            RegionKind::Erased,
        )
    }

    /// Returns the trait object `dyn trait_def<args, regions> + 'region`.
    ///
    /// `regions` names the trait's own region parameters and `region` is the
    /// region of the data the object reaches. Both are contracts about loans and
    /// never part of identity.
    ///
    /// # Panics
    ///
    /// Panics if `args` or `regions` does not match the declaration's arity, for
    /// the same reason as [`TyCtxt::dyn_ty_with`].
    pub fn dyn_ty_with_regions(
        &self,
        trait_def: DefId,
        args: SubstsId,
        bindings: BindingsId,
        regions: RegionList,
        region: RegionKind,
    ) -> TyId {
        if let Some(definition) = self.trait_def(trait_def) {
            let expected = definition.generics.params.len().saturating_sub(1);
            let found = self.substs_len(args);
            assert_eq!(
                found, expected,
                "trait {trait_def:?} expects {expected} type arguments, but received {found}"
            );
        }
        if let Some(generics) = self.generics(trait_def) {
            assert_eq!(
                self.region_list_len(regions),
                generics.regions.len(),
                "trait {trait_def:?} expects {} region argument(s)",
                generics.regions.len()
            );
        }
        self.intern(TyKind::Dyn {
            trait_def,
            args,
            bindings,
            regions,
            region,
        })
    }

    /// Returns the trait object `dyn trait_def<args> + 'region`.
    pub fn dyn_ty_with_region(
        &self,
        trait_def: DefId,
        args: SubstsId,
        bindings: BindingsId,
        region: RegionKind,
    ) -> TyId {
        self.dyn_ty_with_regions(trait_def, args, bindings, RegionList::EMPTY, region)
    }

    /// Returns the principal trait and arguments of `ty` when it is a trait object.
    ///
    /// The associated types the object selects are [`TyCtxt::dyn_bindings`];
    /// they are kept separate because most consumers only need the trait pair.
    pub fn dyn_parts(&self, ty: TyId) -> Option<(DefId, SubstsId)> {
        match self.kind(ty) {
            TyKind::Dyn {
                trait_def, args, ..
            } => Some((trait_def, args)),
            _ => None,
        }
    }

    /// Returns the associated types `ty` selects when it is a trait object.
    pub fn dyn_bindings(&self, ty: TyId) -> Option<BindingsId> {
        match self.kind(ty) {
            TyKind::Dyn { bindings, .. } => Some(bindings),
            _ => None,
        }
    }

    /// Returns the projection `<self_ty as trait>::assoc` with `args`.
    ///
    /// `args` are the flattened arguments of the declaration, excluding `Self`.
    /// The projection is not normalized here: whether it has a definition depends
    /// on the implementations and bounds in scope.
    pub fn projection_ty(&self, assoc: DefId, self_ty: TyId, args: SubstsId) -> TyId {
        self.intern(TyKind::Projection {
            assoc,
            self_ty,
            args,
        })
    }

    /// Returns the declaration, self type, and arguments of a projection.
    pub fn projection_parts(&self, ty: TyId) -> Option<(DefId, TyId, SubstsId)> {
        match self.kind(ty) {
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => Some((assoc, self_ty, args)),
            _ => None,
        }
    }

    /// Returns the principal trait followed by every reachable supertrait.
    ///
    /// The order is depth-first through supertraits in declaration order, the
    /// same order used to flatten vtable methods. A trait reference reached
    /// through several paths appears once; the same trait with different
    /// arguments is a distinct entry. A trait cycle is cut off defensively even
    /// though the declaration checker already rejects it.
    pub fn dyn_trait_refs(&self, ty: TyId) -> Vec<TraitRef> {
        let Some((trait_def, args)) = self.dyn_parts(ty) else {
            return Vec::new();
        };
        let mut refs = Vec::new();
        let mut seen = FxHashSet::default();
        let mut active = FxHashSet::default();
        let principal = TraitRef::new(trait_def, ty, args)
            .with_bindings(self.dyn_bindings(ty).unwrap_or(BindingsId::EMPTY))
            .with_regions(self.dyn_regions(ty));
        self.collect_dyn_trait_refs(principal, &mut refs, &mut seen, &mut active);
        refs
    }

    fn collect_dyn_trait_refs(
        &self,
        current: TraitRef,
        refs: &mut Vec<TraitRef>,
        seen: &mut FxHashSet<TraitRef>,
        active: &mut FxHashSet<DefId>,
    ) {
        if !seen.insert(current) {
            return;
        }
        refs.push(current);
        if !active.insert(current.trait_def) {
            return;
        }
        if let Some(definition) = self.trait_def(current.trait_def) {
            for supertrait in &definition.supertraits {
                if let Some(instantiated) = self.instantiate_supertrait(*supertrait, current) {
                    self.collect_dyn_trait_refs(instantiated, refs, seen, active);
                }
            }
        }
        active.remove(&current.trait_def);
    }

    /// Replaces a trait's `Self` and own arguments in one of its supertraits.
    ///
    /// Returns `None` when the trait declaration is missing or its generic
    /// arity disagrees with `base`, which only malformed internal state can do.
    pub fn instantiate_supertrait(&self, supertrait: TraitRef, base: TraitRef) -> Option<TraitRef> {
        let definition = self.trait_def(base.trait_def)?;
        let mut arguments = Vec::with_capacity(definition.generics.params.len());
        arguments.push(GenericArg::Type(base.self_ty));
        arguments.extend(self.substs_args(base.args));
        if arguments.len() != definition.generics.params.len() {
            return None;
        }
        let substs = self.generic_substs(&arguments);
        let self_ty = self.substitute(supertrait.self_ty, substs);
        let args: Vec<GenericArg> = self
            .substs_args(supertrait.args)
            .into_iter()
            .map(|argument| self.substitute_generic_arg(argument, substs))
            .collect();
        let mut entries: Vec<(DefId, TyId)> = self
            .bindings_entries(supertrait.bindings)
            .into_iter()
            .map(|(assoc, ty)| (assoc, self.substitute(ty, substs)))
            .collect();
        // A trait object may bind an associated type declared by a supertrait
        // through the object's own path. The object stores that binding on its
        // principal trait reference, so carry it to the supertrait that declares
        // the name; the supertrait's own declaration binding still applies when
        // the object does not state one.
        for (assoc, ty) in self.bindings_entries(base.bindings) {
            if self.assoc_type_trait(assoc) != Some(supertrait.trait_def) {
                continue;
            }
            if entries.iter().any(|(existing, _)| *existing == assoc) {
                continue;
            }
            entries.push((assoc, self.substitute(ty, substs)));
        }
        let bindings = if entries.is_empty() {
            BindingsId::EMPTY
        } else {
            self.bindings(&entries)
        };
        Some(
            TraitRef::new(supertrait.trait_def, self_ty, self.generic_substs(&args))
                .with_bindings(bindings),
        )
    }

    /// Returns the type naming non-generic `adt`.
    pub fn adt_ty(&self, adt: AdtId) -> TyId {
        self.adt_ty_with(adt, self.empty_substs())
    }

    /// Returns the type naming `adt` with `args` and no written regions.
    ///
    /// # Panics
    ///
    /// Panics if `args` does not match the declaration's generic arity. This is
    /// an internal invariant: HIR and type checking reject an arity mismatch
    /// before any semantic type is built.
    pub fn adt_ty_with(&self, adt: AdtId, args: SubstsId) -> TyId {
        self.adt_ty_with_regions(adt, args, RegionList::EMPTY)
    }

    /// Returns the type naming `adt` with `args` and the written `regions`.
    ///
    /// The region list is a contract, not a type argument: it carries one entry
    /// per declared region parameter and never changes layout, type identity, or
    /// the monomorphic instance.
    ///
    /// # Panics
    ///
    /// Panics if `args` does not match the declaration's generic arity, for the
    /// same reason as [`TyCtxt::adt_ty_with`].
    pub fn adt_ty_with_regions(&self, adt: AdtId, args: SubstsId, regions: RegionList) -> TyId {
        let expected = self.adt_generic_count(adt) as usize;
        let found = self.substs_len(args);
        assert_eq!(
            found, expected,
            "aggregate {adt:?} expects {expected} type arguments, but received {found}"
        );
        self.intern(TyKind::Adt { adt, args, regions })
    }

    /// Records the aggregate installed for the compiler-provided `ControlFlow`.
    pub fn set_control_flow_adt(&self, adt: AdtId) {
        self.control_flow_adt.set(Some(adt));
    }

    /// Returns `ControlFlow<break_ty, continue_ty>`.
    ///
    /// # Panics
    ///
    /// Panics if the HIR was built without its compiler-provided enum.
    pub fn control_flow_ty(&self, break_ty: TyId, continue_ty: TyId) -> TyId {
        let adt = self
            .control_flow_adt
            .get()
            .expect("every HIR installs the built-in `ControlFlow` enum");
        self.adt_ty_with(adt, self.substs(&[break_ty, continue_ty]))
    }

    /// Records the compiler-provided `Try` and `FromResidual` declarations.
    pub fn set_try_traits(&self, try_trait: DefId, from_residual_trait: DefId) {
        self.try_trait.set(Some(try_trait));
        self.from_residual_trait.set(Some(from_residual_trait));
    }

    /// Returns `Self: Try<Output, Residual>`.
    ///
    /// # Panics
    ///
    /// Panics if the HIR was built without its compiler-provided traits.
    pub fn try_trait_ref(&self, self_ty: TyId, output: TyId, residual: TyId) -> TraitRef {
        let trait_def = self
            .try_trait
            .get()
            .expect("every HIR installs the built-in `Try` trait");
        TraitRef::new(trait_def, self_ty, self.substs(&[output, residual]))
    }

    /// Returns `Self: FromResidual<Residual>`.
    ///
    /// # Panics
    ///
    /// Panics if the HIR was built without its compiler-provided traits.
    pub fn from_residual_trait_ref(&self, self_ty: TyId, residual: TyId) -> TraitRef {
        let trait_def = self
            .from_residual_trait
            .get()
            .expect("every HIR installs the built-in `FromResidual` trait");
        TraitRef::new(trait_def, self_ty, self.substs(&[residual]))
    }

    /// Returns the tuple type `(elements...)`.
    ///
    /// The empty tuple is the unit type, so `tuple_ty(&[])` returns `()`.  Tuple
    /// types are structural: the element list is interned once and every
    /// occurrence of the same list shares one [`TupleId`].
    pub fn tuple_ty(&self, elements: &[TyId]) -> TyId {
        if elements.is_empty() {
            return self.unit_ty();
        }
        let tuple = {
            let mut interner = self.tuple_interner.borrow_mut();
            match interner.get(elements) {
                Some(&tuple) => tuple,
                None => {
                    let tuple = self.tuples.borrow_mut().push(elements.to_vec());
                    interner.insert(elements.to_vec(), tuple);
                    tuple
                }
            }
        };
        self.intern(TyKind::Tuple(tuple))
    }

    /// Returns the tuple id of `ty` when it is a non-unit tuple.
    pub fn tuple_id(&self, ty: TyId) -> Option<TupleId> {
        match self.kind(ty) {
            TyKind::Tuple(tuple) => Some(tuple),
            _ => None,
        }
    }

    /// Returns the element types of a tuple in declaration order.
    pub fn tuple_elements(&self, tuple: TupleId) -> Vec<TyId> {
        self.tuples.borrow()[tuple].clone()
    }

    /// Returns the number of elements of a tuple.
    pub fn tuple_len(&self, tuple: TupleId) -> usize {
        self.tuples.borrow()[tuple].len()
    }

    /// Returns one element type of a tuple, if the index is in range.
    pub fn tuple_element(&self, tuple: TupleId, index: usize) -> Option<TyId> {
        self.tuples.borrow()[tuple].get(index).copied()
    }

    /// Returns the number of interned tuple element lists.
    pub fn tuple_len_total(&self) -> usize {
        self.tuples.borrow().len()
    }

    /// Returns the unsized C function signature type for `signature`.
    ///
    /// The signature is interned structurally, so two occurrences with the same
    /// ABI, parameters, result, and variadicity share one [`TyId`]. The returned
    /// type is the pointee of a raw function pointer, never a value type.
    pub fn fn_sig_ty(&self, signature: FnSigDef) -> TyId {
        let id = {
            let mut interner = self.fn_sig_interner.borrow_mut();
            match interner.get(&signature) {
                Some(&id) => id,
                None => {
                    let id = self.fn_sigs.borrow_mut().push(signature.clone());
                    interner.insert(signature, id);
                    id
                }
            }
        };
        self.intern(TyKind::FnSig(id))
    }

    /// Returns one interned C function signature.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this context.
    pub fn fn_sig(&self, id: FnSigId) -> FnSigDef {
        self.fn_sigs.borrow()[id].clone()
    }

    /// Returns the signature of `ty` when it is a C function signature.
    pub fn fn_sig_id(&self, ty: TyId) -> Option<FnSigId> {
        match self.kind(ty) {
            TyKind::FnSig(id) => Some(id),
            _ => None,
        }
    }

    /// Returns the C function signature and pointer kind of a raw function
    /// pointer type.
    ///
    /// The name is explicit about the C spelling: a Seal function pointer is
    /// [`TyCtxt::fn_ptr_parts`], which describes a sized value instead of the
    /// pointee of a raw pointer.
    pub fn c_fn_ptr_parts(&self, ty: TyId) -> Option<(RawPtrKind, FnSigDef)> {
        let (kind, pointee) = self.raw_parts(ty)?;
        let id = self.fn_sig_id(pointee)?;
        Some((kind, self.fn_sig(id)))
    }

    /// Returns the interned Seal function pointer type for `definition`.
    ///
    /// The definition is interned structurally, so two occurrences with the
    /// same parameters, result, and safety qualifier share one [`TyId`].
    pub fn fn_ptr_ty(&self, definition: FnPtrDef) -> TyId {
        let id = {
            let mut interner = self.fn_ptr_interner.borrow_mut();
            match interner.get(&definition) {
                Some(&id) => id,
                None => {
                    let id = self.fn_ptrs.borrow_mut().push(definition.clone());
                    interner.insert(definition, id);
                    id
                }
            }
        };
        self.intern(TyKind::FnPtr(id))
    }

    /// Returns one interned Seal function pointer definition.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this context.
    pub fn fn_ptr_def(&self, id: FnPtrId) -> FnPtrDef {
        self.fn_ptrs.borrow()[id].clone()
    }

    /// Returns the definition of `ty` when it is a Seal function pointer.
    pub fn fn_ptr_parts(&self, ty: TyId) -> Option<FnPtrDef> {
        match self.kind(ty) {
            TyKind::FnPtr(id) => Some(self.fn_ptr_def(id)),
            _ => None,
        }
    }

    /// Returns the struct field template with the given definition in `adt`.
    ///
    /// Enum fields live on their variant; use [`TyCtxt::variant_field`] for
    /// those. Use [`TyCtxt::field_ty`] when the instantiated type is needed.
    pub fn field(&self, adt: AdtId, def: DefId) -> Option<FieldDef> {
        self.adts.borrow()[adt].field(def).copied()
    }

    /// Returns the struct field with the given name in `adt`, as a template.
    pub fn field_by_name(&self, adt: AdtId, name: Symbol) -> Option<FieldDef> {
        self.adts.borrow()[adt].field_by_name(name).copied()
    }

    /// Returns the instantiated type of a struct field.
    pub fn field_ty(&self, adt: AdtId, args: SubstsId, def: DefId) -> Option<TyId> {
        self.field(adt, def)
            .map(|field| self.substitute(field.ty, args))
    }

    /// Returns the instantiated type of a struct field with the instance's
    /// regions applied.
    ///
    /// The field template names the aggregate's region parameters; the instance
    /// supplies one region per parameter, so the field's contract is the one the
    /// value was built with.
    pub fn field_ty_with_regions(
        &self,
        adt: AdtId,
        args: SubstsId,
        regions: RegionList,
        def: DefId,
    ) -> Option<TyId> {
        let owner = self.adt(adt).def;
        self.field(adt, def)
            .map(|field| self.apply_region_list(owner, self.substitute(field.ty, args), regions))
    }

    /// Returns the instantiated type of a struct field selected by name.
    pub fn field_by_name_ty(&self, adt: AdtId, args: SubstsId, name: Symbol) -> Option<TyId> {
        self.field_by_name(adt, name)
            .map(|field| self.substitute(field.ty, args))
    }

    /// Returns the enum variant at `variant` in `adt`.
    pub fn variant(&self, adt: AdtId, variant: VariantIdx) -> Option<VariantDef> {
        self.adts.borrow()[adt].variant(variant).cloned()
    }

    /// Returns the field template with the given definition inside `variant`.
    pub fn variant_field(&self, adt: AdtId, variant: VariantIdx, def: DefId) -> Option<FieldDef> {
        self.adts.borrow()[adt]
            .variant(variant)
            .and_then(|variant| variant.field(def))
            .copied()
    }

    /// Returns the instantiated type of an enum variant field.
    pub fn variant_field_ty(
        &self,
        adt: AdtId,
        args: SubstsId,
        variant: VariantIdx,
        def: DefId,
    ) -> Option<TyId> {
        self.variant_field(adt, variant, def)
            .map(|field| self.substitute(field.ty, args))
    }

    /// Returns the instantiated type of an enum variant field with the
    /// instance's regions applied.
    pub fn variant_field_ty_with_regions(
        &self,
        adt: AdtId,
        args: SubstsId,
        regions: RegionList,
        variant: VariantIdx,
        def: DefId,
    ) -> Option<TyId> {
        let owner = self.adt(adt).def;
        self.variant_field(adt, variant, def)
            .map(|field| self.apply_region_list(owner, self.substitute(field.ty, args), regions))
    }

    /// Returns the number of interned types.
    pub fn len(&self) -> usize {
        self.kinds.borrow().len()
    }

    /// Returns `true` if no type has been interned.
    pub fn is_empty(&self) -> bool {
        self.kinds.borrow().is_empty()
    }

    /// Returns the `bool` type.
    pub fn bool_ty(&self) -> TyId {
        self.intern(TyKind::Bool)
    }

    /// Returns the `char` type.
    pub fn char_ty(&self) -> TyId {
        self.intern(TyKind::Char)
    }

    /// Returns the unsized `str` type.
    pub fn str_ty(&self) -> TyId {
        self.intern(TyKind::Str)
    }

    /// Returns the unit type `()`.
    pub fn unit_ty(&self) -> TyId {
        self.intern(TyKind::Unit)
    }

    /// Returns the never type `!`.
    pub fn never_ty(&self) -> TyId {
        self.intern(TyKind::Never)
    }

    /// Returns the error type used during recovery.
    pub fn error_ty(&self) -> TyId {
        self.intern(TyKind::Error)
    }

    /// Returns a signed integer type.
    pub fn int_ty(&self, int: IntTy) -> TyId {
        self.intern(TyKind::Int(int))
    }

    /// Returns an unsigned integer type.
    pub fn uint_ty(&self, uint: UintTy) -> TyId {
        self.intern(TyKind::Uint(uint))
    }

    /// Returns a floating-point type.
    pub fn float_ty(&self, float: FloatTy) -> TyId {
        self.intern(TyKind::Float(float))
    }

    /// Returns the shared reference type `*T`.
    pub fn ref_ty(&self, pointee: TyId) -> TyId {
        self.ref_ty_with(RefKind::Shared, pointee)
    }

    /// Returns the exclusive reference type `*mut T`.
    pub fn mut_ref_ty(&self, pointee: TyId) -> TyId {
        self.ref_ty_with(RefKind::Exclusive, pointee)
    }

    /// Returns the reference type with `kind` and no written region.
    pub fn ref_ty_with(&self, kind: RefKind, pointee: TyId) -> TyId {
        self.intern(TyKind::Ref {
            kind,
            region: RegionKind::Erased,
            pointee,
        })
    }

    /// Returns the reference type `*'region T` or `*mut 'region T`.
    pub fn ref_ty_with_region(&self, kind: RefKind, region: RegionKind, pointee: TyId) -> TyId {
        self.intern(TyKind::Ref {
            kind,
            region,
            pointee,
        })
    }

    /// Returns the kind and pointee of `ty` when it is a reference.
    ///
    /// The region is deliberately not part of the answer: callers that do not
    /// carry a contract see the same pair they always did. Use
    /// [`TyCtxt::ref_parts_with_region`] when the annotation matters.
    pub fn ref_parts(&self, ty: TyId) -> Option<(RefKind, TyId)> {
        match self.kind(ty) {
            TyKind::Ref { kind, pointee, .. } => Some((kind, pointee)),
            _ => None,
        }
    }

    /// Returns the read-only raw pointer type `*raw T`.
    pub fn raw_ptr_ty(&self, pointee: TyId) -> TyId {
        self.raw_ptr_ty_with(RawPtrKind::Const, pointee)
    }

    /// Returns the writable raw pointer type `*raw mut T`.
    pub fn raw_mut_ptr_ty(&self, pointee: TyId) -> TyId {
        self.raw_ptr_ty_with(RawPtrKind::Mut, pointee)
    }

    /// Returns the raw pointer type with `kind`.
    pub fn raw_ptr_ty_with(&self, kind: RawPtrKind, pointee: TyId) -> TyId {
        self.intern(TyKind::RawPtr { kind, pointee })
    }

    /// Returns the kind and pointee of `ty` when it is a raw pointer.
    pub fn raw_parts(&self, ty: TyId) -> Option<(RawPtrKind, TyId)> {
        match self.kind(ty) {
            TyKind::RawPtr { kind, pointee } => Some((kind, pointee)),
            _ => None,
        }
    }

    /// Returns the type standing for the inference variable `var`.
    pub fn infer_ty(&self, var: InferTyId) -> TyId {
        self.intern(TyKind::Infer(var))
    }

    /// Returns `true` if values of `ty` are duplicated bitwise instead of moved.
    ///
    /// This is decision D2 of the memory model. An unresolved inference variable
    /// reports `false`: whether it is `Copy` is not known yet, so a caller that
    /// might move the value must resolve the type first. A declared parameter is
    /// not `Copy` without a `Copy` bound; use [`TyCtxt::is_copy_with`] when a
    /// parameter environment is available. A user-defined aggregate is `Copy`
    /// only after an explicit `impl Copy`; see [`TyCtxt::is_copy_with`].
    pub fn is_copy(&self, ty: TyId) -> bool {
        self.is_copy_with(ty, &ParamEnv::new())
    }

    /// Returns `true` if values of `ty` are duplicated bitwise under `env`.
    ///
    /// Scalars, references, raw pointers, `()`, and `!` are always `Copy`.
    /// Arrays and tuples propagate from their elements, and a parameter asks
    /// `env` for a `Copy` bound. A user-defined aggregate is `Copy` only after
    /// an explicit `impl Copy` and only when every field of every variant is
    /// `Copy` under `env`. The query substitutes the aggregate's arguments into
    /// each field before it recurses, so `Wrapper<NonCopy>` is not `Copy` merely
    /// because `Wrapper<T>` opted in.
    pub fn is_copy_with(&self, ty: TyId, env: &ParamEnv) -> bool {
        self.is_copy_inner(ty, env, &mut FxHashSet::default())
    }

    fn is_copy_inner(
        &self,
        ty: TyId,
        env: &ParamEnv,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> bool {
        match self.kind(ty) {
            TyKind::Bool
            | TyKind::Char
            | TyKind::Int(_)
            | TyKind::Uint(_)
            | TyKind::Float(_)
            | TyKind::Ref { .. }
            | TyKind::RawPtr { .. }
            | TyKind::FnPtr(_)
            | TyKind::Unit
            | TyKind::Never
            | TyKind::Error => true,
            // An array copies exactly when its element copies. Unlike a struct,
            // it gains nothing from an explicit opt-in: its elements already
            // decide whether a bitwise copy is safe.
            TyKind::Array { element, .. } => self.is_copy_inner(element, env, visiting),
            // A tuple is a structural product of independent values, so it is
            // `Copy` exactly when every element is. This mirrors arrays and is
            // what makes `(i32, bool)` usable in a loop without a move.
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .all(|element| self.is_copy_inner(*element, env, visiting)),
            TyKind::Param(param) => env.has_copy(param),
            // The declaration decides: `Copy` entails `Sized`, and lowering
            // rejects a definition that is not `Copy` for a `Copy` associated
            // type before this query is used. A concrete projection answers from
            // the definition it resolves to.
            TyKind::Projection { assoc, .. } => match self.concrete_projection(ty) {
                Some(definition) => self.is_copy_inner(definition, env, visiting),
                None => self
                    .assoc_type_def(assoc)
                    .is_some_and(|declaration| declaration.has_copy()),
            },
            TyKind::Adt { adt, args, .. } => {
                // A closure is not a user aggregate: its environment is Copy
                // exactly when type checking recorded that every capture is.
                if self.adts.borrow()[adt].kind == AdtKind::Closure {
                    return self
                        .closure_copy
                        .borrow()
                        .get(&adt)
                        .copied()
                        .unwrap_or(false);
                }
                // The opt-in is the first gate: fields alone never make a
                // nominal aggregate `Copy`.
                if self.copy_impl(adt).is_none() {
                    return false;
                }
                let key = (adt, args);
                if !visiting.insert(key) {
                    // A by-value cycle has no finite value to copy; type
                    // checking reports it and stops before this query matters.
                    return false;
                }
                let def = self.adt(adt);
                let mut copy = true;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if !self.is_copy_inner(field_ty, env, visiting) {
                        copy = false;
                        break;
                    }
                }
                // Removing the key lets the same aggregate appear in sibling
                // fields without reporting a cycle.
                visiting.remove(&key);
                copy
            }
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Opaque { .. }
            | TyKind::FnSig(_)
            | TyKind::Infer(_) => false,
        }
    }

    /// Returns `true` if `ty` has a size known at compile time.
    ///
    /// `str` and slices are unsized; an unresolved inference variable reports
    /// `false` because its size is not known yet. An enum is sized when every
    /// field of every variant is sized, because any of them may be the variant
    /// the value holds.
    pub fn is_sized(&self, ty: TyId) -> bool {
        self.is_sized_inner(ty, &mut FxHashSet::default())
    }

    fn is_sized_inner(&self, ty: TyId, visiting: &mut FxHashSet<(AdtId, SubstsId)>) -> bool {
        match self.kind(ty) {
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Opaque { .. }
            | TyKind::FnSig(_)
            | TyKind::Infer(_) => false,
            TyKind::Param(param) => self.param_sizedness(param) == Sizedness::Sized,
            // The declaration decides: a projection is sized unless it is
            // declared `?Sized`, exactly like a generic parameter. A projection
            // whose base and arguments are concrete resolves to the definition,
            // and that definition decides for this instance.
            TyKind::Projection { assoc, .. } => match self.concrete_projection(ty) {
                Some(definition) => self.is_sized_inner(definition, visiting),
                None => self.assoc_type_sizedness(assoc) == Sizedness::Sized,
            },
            // A function pointer is one machine word, whatever its signature
            // contains: the parameters and result describe calls, not storage.
            TyKind::FnPtr(_) => true,
            TyKind::Array { element, .. } => self.is_sized_inner(element, visiting),
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .all(|element| self.is_sized_inner(*element, visiting)),
            TyKind::Adt { adt, args, .. } => {
                let key = (adt, args);
                if !visiting.insert(key) {
                    // A by-value cycle has no finite size; type checking reports
                    // it and stops before layout.
                    return false;
                }
                let def = self.adt(adt);
                let mut sized = true;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if !self.is_sized_inner(field_ty, visiting) {
                        sized = false;
                        break;
                    }
                }
                visiting.remove(&key);
                sized
            }
            _ => true,
        }
    }

    /// Records that the aggregate `adt` opted into `Copy`.
    ///
    /// Lowering calls this once per validated `impl Copy for T`. The returned
    /// declaration is the one previously recorded for the same aggregate, so
    /// the caller can reject a duplicate instead of replacing it silently.
    #[must_use]
    pub fn set_copy_impl(&self, adt: AdtId, implementation: DefId) -> Option<DefId> {
        self.copy_impls.borrow_mut().insert(adt, implementation)
    }

    /// Records whether the checked closure environment `adt` is `Copy`.
    ///
    /// Type checking calls this once per closure after the capture storage has
    /// been classified. The answer is derived from the captures, not from a
    /// user implementation, and later queries never recompute it.
    pub fn set_closure_copy(&self, adt: AdtId, copy: bool) {
        self.closure_copy.borrow_mut().insert(adt, copy);
    }

    /// Returns the `impl Copy` declaration of `adt`, if the aggregate opted in.
    pub fn copy_impl(&self, adt: AdtId) -> Option<DefId> {
        self.copy_impls.borrow().get(adt)
    }

    /// Removes and returns the `impl Copy` declaration of `adt`.
    ///
    /// Lowering uses this while validating a provisional candidate whose fields
    /// turn out not to be `Copy`; a query must never observe that candidate.
    pub fn remove_copy_impl(&self, adt: AdtId) -> Option<DefId> {
        self.copy_impls.borrow_mut().remove(adt)
    }

    /// Records the destructor the aggregate `adt` declares.
    ///
    /// Lowering calls this once per validated `impl Drop for T`, after checking
    /// that the implementation covers the whole declaration. The returned method
    /// is the destructor previously recorded for the same aggregate, which lets
    /// the caller reject a duplicate instead of replacing one silently.
    #[must_use]
    pub fn set_drop_method(&self, adt: AdtId, method: DefId) -> Option<DefId> {
        self.drop_impls.borrow_mut().insert(adt, method)
    }

    /// Returns the destructor `adt` declares, if any.
    ///
    /// The method is the body of the aggregate's `impl Drop`; its instantiation
    /// for one type argument list is what the drop glue calls.
    pub fn drop_method(&self, adt: AdtId) -> Option<DefId> {
        self.drop_impls.borrow().get(adt)
    }

    /// Returns `true` if dropping a value of `ty` runs a destructor.
    ///
    /// A declared destructor makes an aggregate answer `true` on its own; a
    /// reference to any such aggregate does not, because dropping a reference
    /// never drops the pointee. Scalars, `bool`, `char`, `str`, `()`, `!`,
    /// and references are trivially disposable. Arrays, slices, and tuples
    /// propagate from their elements, and an aggregate without a destructor
    /// spreads the question over every field of every variant.
    ///
    /// A type parameter reports `true`, conservatively: monomorphization
    /// replaces it with a concrete type, whose drop glue is empty when that type
    /// has no destructor. Reporting `false` would skip the destructor of every
    /// type argument that has one. A trait object reports `true` because an
    /// unsized tail drops through its vtable. An unresolved variable reports
    /// `false`; the caller must resolve it first, as with [`TyCtxt::is_copy`].
    pub fn needs_drop(&self, ty: TyId) -> bool {
        self.needs_drop_with(ty, &ParamEnv::new())
    }

    /// Returns `true` if dropping a value of `ty` runs a destructor under `env`.
    ///
    /// A `Copy` parameter cannot run a destructor, so a `union Slot<T: Copy>`
    /// has dropless fields. A union without a declared destructor never walks
    /// its fields: every field was already required to be dropless, and a union
    /// has no active-field tag at drop time.
    pub fn needs_drop_with(&self, ty: TyId, env: &ParamEnv) -> bool {
        self.needs_drop_inner(ty, env, &mut FxHashSet::default())
    }

    fn needs_drop_inner(
        &self,
        ty: TyId,
        env: &ParamEnv,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> bool {
        match self.kind(ty) {
            TyKind::Param(param) => !env.has_copy(param),
            // A `Copy` associated type cannot run a destructor; every other one
            // may, because the definition is only known per implementation. A
            // concrete projection asks the definition it resolves to.
            TyKind::Projection { assoc, .. } => match self.concrete_projection(ty) {
                Some(definition) => self.needs_drop_inner(definition, env, visiting),
                None => !self
                    .assoc_type_def(assoc)
                    .is_some_and(|declaration| declaration.has_copy()),
            },
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.needs_drop_inner(element, env, visiting)
            }
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.needs_drop_inner(*element, env, visiting)),
            TyKind::Adt { adt, args, .. } => {
                // A compiler-marked wrapper owns no value to drop: its bytes
                // belong to the caller, so neither its fields nor a declared
                // destructor run. The HIR refuses a `Drop` implementation on
                // such a wrapper before this query is used for lowering.
                if self.adts.borrow()[adt].is_dropless() {
                    return false;
                }
                // A declared destructor answers before the fields: its glue runs
                // the destructor and then drops the fields itself.
                if self.drop_method(adt).is_some() {
                    return true;
                }
                if self.adts.borrow()[adt].is_union() {
                    // A native union has no field drop glue by construction.
                    // Validation rejects a droppable field before this query is
                    // used for lowering or code generation.
                    return false;
                }
                let key = (adt, args);
                if !visiting.insert(key) {
                    return false;
                }
                let def = self.adt(adt);
                let mut needs_drop = false;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if self.needs_drop_inner(field_ty, env, visiting) {
                        needs_drop = true;
                        break;
                    }
                }
                visiting.remove(&key);
                needs_drop
            }
            // A trait object owns a concrete value whose destructor is
            // selected by the vtable. It never exists by value, but an unsized
            // tail still needs its drop glue.
            TyKind::Dyn { .. } => true,
            _ => false,
        }
    }

    /// Returns the type a projection names when nothing is left to substitute.
    ///
    /// This is the answer for a query that compares types structurally: unsizing,
    /// layout, and the property queries. It returns `None` for a projection that
    /// still contains a declared parameter or an inference variable, which stays
    /// unresolved until it is substituted.
    pub fn concrete_definition(&self, ty: TyId) -> Option<TyId> {
        self.concrete_projection(ty)
    }

    /// Returns the definition of a projection that names no declared parameter.
    ///
    /// A property query answers from the declaration, which is the only sound
    /// rule while the argument is unknown. When the base and the arguments are
    /// concrete, the definition is already knowable, so the query answers from it
    /// instead: a struct whose `?Sized` tail an implementation fills with an array
    /// is sized in that instance, and layout has to see that.
    ///
    /// The result is only accepted when normalization fully resolves the
    /// projection. A base or an argument that still contains an inference
    /// variable falls back to the declaration, exactly like a parameter does.
    fn concrete_projection(&self, ty: TyId) -> Option<TyId> {
        if !matches!(self.kind(ty), TyKind::Projection { .. }) || self.contains_param(ty) {
            return None;
        }
        let normalized = self.normalize(ty, &ParamEnv::new());
        (normalized.status == crate::NormalizeStatus::Resolved && normalized.ty != ty)
            .then_some(normalized.ty)
    }

    /// Returns `true` if `ty` is, or contains by value, a reference.
    ///
    /// Borrow checking uses this when a value carries loans inside an
    /// aggregate: moving the aggregate must keep those loans alive.
    pub fn contains_reference(&self, ty: TyId) -> bool {
        self.contains_reference_inner(ty, &mut FxHashSet::default())
    }

    fn contains_reference_inner(
        &self,
        ty: TyId,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> bool {
        match self.kind(ty) {
            // A projection may be instantiated with any type, so the answer is
            // conservative until monomorphization selects the definition.
            TyKind::Ref { .. } | TyKind::Param(_) | TyKind::Projection { .. } => true,
            TyKind::Slice { element } | TyKind::Array { element, .. } => {
                self.contains_reference_inner(element, visiting)
            }
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.contains_reference_inner(*element, visiting)),
            TyKind::Dyn { args, .. } => self
                .type_args(args)
                .into_iter()
                .any(|argument| self.contains_reference_inner(argument, visiting)),
            // The signature is part of the value's type, so a function pointer
            // whose call can receive a reference carries one indirectly.
            TyKind::FnPtr(id) => {
                let definition = self.fn_ptr_def(id);
                definition
                    .params
                    .iter()
                    .any(|parameter| self.contains_reference_inner(*parameter, visiting))
                    || self.contains_reference_inner(definition.ret, visiting)
            }
            TyKind::Adt { adt, args, .. } => {
                let key = (adt, args);
                if !visiting.insert(key) {
                    return false;
                }
                let def = self.adt(adt);
                let mut contains = false;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if self.contains_reference_inner(field_ty, visiting) {
                        contains = true;
                        break;
                    }
                }
                visiting.remove(&key);
                contains
            }
            _ => false,
        }
    }

    /// Returns `true` if `ty` is, or contains by value, an exclusive reference.
    ///
    /// The call-site checker uses this when an aggregate argument carries a
    /// `*mut T` field: passing it grants the callee write access to the field's
    /// pointee, so the storage has to stay disjoint from every exclusive
    /// argument. The walk has the same cycle guard as [`Self::contains_reference`].
    pub fn contains_exclusive_reference(&self, ty: TyId) -> bool {
        self.contains_exclusive_reference_inner(ty, &mut FxHashSet::default())
    }

    fn contains_exclusive_reference_inner(
        &self,
        ty: TyId,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> bool {
        match self.kind(ty) {
            TyKind::Ref { kind, .. } => kind.is_exclusive(),
            TyKind::Param(_) | TyKind::Projection { .. } => true,
            TyKind::Slice { element } | TyKind::Array { element, .. } => {
                self.contains_exclusive_reference_inner(element, visiting)
            }
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.contains_exclusive_reference_inner(*element, visiting)),
            TyKind::Dyn { args, .. } => self
                .type_args(args)
                .into_iter()
                .any(|argument| self.contains_exclusive_reference_inner(argument, visiting)),
            TyKind::FnPtr(id) => {
                let definition = self.fn_ptr_def(id);
                definition
                    .params
                    .iter()
                    .any(|parameter| self.contains_exclusive_reference_inner(*parameter, visiting))
                    || self.contains_exclusive_reference_inner(definition.ret, visiting)
            }
            TyKind::Adt { adt, args, .. } => {
                let key = (adt, args);
                if !visiting.insert(key) {
                    return false;
                }
                let def = self.adt(adt);
                let mut contains = false;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if self.contains_exclusive_reference_inner(field_ty, visiting) {
                        contains = true;
                        break;
                    }
                }
                visiting.remove(&key);
                contains
            }
            _ => false,
        }
    }

    /// Returns `true` if `ty` is, or contains by value, a raw pointer.
    ///
    /// Each pointer kind answers `true` for itself. The walk stops at any
    /// pointer, because the pointee is reached only through it; aliasing and
    /// effect summaries use this to find bodies that may reach storage through
    /// the unsafe layer.
    pub fn contains_raw_pointer(&self, ty: TyId) -> bool {
        self.contains_raw_pointer_inner(ty, &mut FxHashSet::default())
    }

    fn contains_raw_pointer_inner(
        &self,
        ty: TyId,
        visiting: &mut FxHashSet<(AdtId, SubstsId)>,
    ) -> bool {
        match self.kind(ty) {
            TyKind::RawPtr { .. } => true,
            // A parameter or an associated type may be instantiated with a raw
            // pointer, so the walk cannot rule it out before monomorphization.
            TyKind::Param(_) | TyKind::Projection { .. } => true,
            TyKind::Slice { element } | TyKind::Array { element, .. } => {
                self.contains_raw_pointer_inner(element, visiting)
            }
            TyKind::Tuple(tuple) => self
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.contains_raw_pointer_inner(*element, visiting)),
            TyKind::Dyn { args, .. } => self
                .type_args(args)
                .into_iter()
                .any(|argument| self.contains_raw_pointer_inner(argument, visiting)),
            TyKind::Adt { adt, args, .. } => {
                let key = (adt, args);
                if !visiting.insert(key) {
                    return false;
                }
                let def = self.adt(adt);
                let mut contains = false;
                for field in def.all_fields() {
                    let field_ty = self.substitute(field.ty, args);
                    if self.contains_raw_pointer_inner(field_ty, visiting) {
                        contains = true;
                        break;
                    }
                }
                visiting.remove(&key);
                contains
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::adt::{AdtKind, FieldDef, VariantDef};
    use crate::id::VariantIdx;
    use crate::kind::{FloatTy, IntTy, RefKind, TyKind, UintTy};
    use seal_def::DefId;
    use seal_symbol::Interner;

    use super::TyCtxt;
    use crate::{Abi, Bound, FnSigDef, ParamEnv, PointerMetadata, RegionKind, Sizedness, TyId};

    fn def(index: u32) -> DefId {
        DefId::from_u32(index).expect("test definitions are small")
    }

    /// Builds a struct whose fields are named `first`, `second`, ...
    fn struct_fields(
        ctxt: &TyCtxt,
        interner: &Interner,
        name: &str,
        owner: u32,
        fields: &[TyId],
    ) -> (crate::AdtId, TyId) {
        let names = ["first", "second", "third", "fourth"];
        let adt = ctxt.push_adt(def(owner), interner.intern(name), AdtKind::Struct);
        let fields = fields
            .iter()
            .enumerate()
            .map(|(index, ty)| FieldDef {
                def: def(owner + 1 + index as u32),
                name: Some(interner.intern(names[index])),
                ty: *ty,
            })
            .collect();
        ctxt.fill_adt(adt, fields);
        (adt, ctxt.adt_ty(adt))
    }

    #[test]
    fn interning_is_deduplicated() {
        let ctxt = TyCtxt::new();
        let first = ctxt.int_ty(IntTy::I32);
        let second = ctxt.int_ty(IntTy::I32);
        assert_eq!(first, second);
        assert_eq!(ctxt.len(), 1);
        assert!(!ctxt.is_empty());
    }

    #[test]
    fn concurrent_interning_yields_one_id_per_kind() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let ids: Vec<TyId> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let ctxt = &ctxt;
                    scope.spawn(move || (0..64).map(|_| ctxt.ref_ty(int)).collect::<Vec<_>>())
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().expect("worker joins"))
                .collect()
        });
        assert!(ids.iter().all(|id| *id == ids[0]));
        assert_eq!(ctxt.len(), 2, "one int and one reference type are interned");
    }

    #[test]
    fn distinct_kinds_get_distinct_ids() {
        let ctxt = TyCtxt::new();
        let ids = [
            ctxt.bool_ty(),
            ctxt.char_ty(),
            ctxt.str_ty(),
            ctxt.unit_ty(),
            ctxt.never_ty(),
            ctxt.error_ty(),
            ctxt.int_ty(IntTy::I8),
            ctxt.int_ty(IntTy::I64),
            ctxt.uint_ty(UintTy::U8),
            ctxt.uint_ty(UintTy::Usize),
            ctxt.float_ty(FloatTy::F32),
            ctxt.float_ty(FloatTy::F64),
        ];
        let unique: std::collections::BTreeSet<_> = ids.iter().map(|id| id.index()).collect();
        assert_eq!(unique.len(), ids.len());
        assert_eq!(ctxt.len(), ids.len());
    }

    #[test]
    fn kind_round_trips() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I16);
        assert_eq!(ctxt.kind(int), TyKind::Int(IntTy::I16));
        let ptr = ctxt.ref_ty(int);
        assert_eq!(
            ctxt.kind(ptr),
            TyKind::Ref {
                kind: RefKind::Shared,
                region: RegionKind::Erased,
                pointee: int
            }
        );
        let unit = ctxt.unit_ty();
        let error = ctxt.error_ty();
        assert_eq!(ctxt.kind(unit), TyKind::Unit);
        assert_eq!(ctxt.kind(error), TyKind::Error);
    }

    #[test]
    fn references_are_interned_structurally() {
        let ctxt = TyCtxt::new();
        let inner = ctxt.int_ty(IntTy::I32);
        let first = ctxt.ref_ty(inner);
        let second = ctxt.ref_ty(inner);
        assert_eq!(first, second);

        let nested = ctxt.ref_ty(first);
        assert_eq!(
            ctxt.kind(nested),
            TyKind::Ref {
                kind: RefKind::Shared,
                region: RegionKind::Erased,
                pointee: first
            }
        );
        assert_ne!(nested, first);
        assert_eq!(ctxt.len(), 3);
    }

    #[test]
    fn reference_kinds_are_distinct_types() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let shared = ctxt.ref_ty(int);
        let exclusive = ctxt.mut_ref_ty(int);

        assert_ne!(shared, exclusive);
        assert_eq!(ctxt.ref_parts(shared), Some((RefKind::Shared, int)));
        assert_eq!(ctxt.ref_parts(exclusive), Some((RefKind::Exclusive, int)));
        assert_eq!(ctxt.ref_parts(int), None);
        assert_eq!(ctxt.ref_ty_with(RefKind::Exclusive, int), exclusive);
    }

    #[test]
    fn scalars_and_references_are_copy() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let pointer = ctxt.ref_ty(int);
        let exclusive = ctxt.mut_ref_ty(int);
        for ty in [
            int,
            ctxt.uint_ty(UintTy::U128),
            ctxt.float_ty(FloatTy::F64),
            ctxt.bool_ty(),
            ctxt.char_ty(),
            ctxt.unit_ty(),
            ctxt.never_ty(),
            pointer,
            exclusive,
        ] {
            assert!(ctxt.is_copy(ty), "{ty:?} must be Copy");
        }
    }

    #[test]
    fn pointer_metadata_separates_thin_fat_and_dependent_pointees() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let opaque = ctxt.opaque_ty(def(1), interner.intern("Opaque"));
        let signature = ctxt.fn_sig_ty(FnSigDef {
            abi: Abi::C,
            params: Vec::new(),
            ret: ctxt.unit_ty(),
            variadic: false,
        });
        let object = ctxt.dyn_ty(def(2), ctxt.empty_substs());
        let param = ctxt.push_param(def(3), def(4), 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);

        assert_eq!(ctxt.pointer_metadata(int), PointerMetadata::Thin);
        assert_eq!(ctxt.pointer_metadata(opaque), PointerMetadata::Thin);
        assert_eq!(ctxt.pointer_metadata(signature), PointerMetadata::Thin);
        assert_eq!(
            ctxt.pointer_metadata(ctxt.str_ty()),
            PointerMetadata::Length
        );
        assert_eq!(
            ctxt.pointer_metadata(ctxt.slice_ty(int)),
            PointerMetadata::Length
        );
        assert_eq!(ctxt.pointer_metadata(object), PointerMetadata::Vtable);
        assert_eq!(ctxt.pointer_metadata(param_ty), PointerMetadata::Thin);
        assert!(ctxt.is_sized(param_ty));

        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        assert!(!ctxt.is_sized(param_ty));
        assert_eq!(
            ctxt.pointer_metadata(param_ty),
            PointerMetadata::Dependent(param_ty)
        );
    }

    #[test]
    fn reference_representation_accepts_every_supported_pointee() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let param = ctxt.push_param(def(3), def(4), 0, interner.intern("T"));
        for pointee in [
            int,
            ctxt.str_ty(),
            ctxt.slice_ty(int),
            ctxt.dyn_ty(def(2), ctxt.empty_substs()),
            ctxt.param_ty(param),
        ] {
            assert!(
                ctxt.reference_pointee_supported(pointee),
                "{pointee:?} must have a reference representation"
            );
        }
    }

    #[test]
    fn reference_representation_rejects_layoutless_pointees() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let opaque = ctxt.opaque_ty(def(1), interner.intern("Opaque"));
        let signature = ctxt.fn_sig_ty(FnSigDef {
            abi: Abi::C,
            params: Vec::new(),
            ret: ctxt.unit_ty(),
            variadic: false,
        });
        for pointee in [
            opaque,
            signature,
            ctxt.never_ty(),
            ctxt.error_ty(),
            ctxt.infer_ty(crate::InferTyId::from_u32(0).expect("zero is representable")),
        ] {
            assert!(
                !ctxt.reference_pointee_supported(pointee),
                "{pointee:?} must not have a reference representation"
            );
        }
    }

    #[test]
    fn dyn_is_unsized_not_copy_and_drops_through_its_vtable() {
        let ctxt = TyCtxt::new();
        let object = ctxt.dyn_ty(def(0), ctxt.empty_substs());
        assert!(!ctxt.is_copy(object));
        assert!(!ctxt.is_sized(object));
        assert!(ctxt.needs_drop(object));
        assert!(!ctxt.contains_reference(object));
        assert!(!ctxt.contains_exclusive_reference(object));
        assert_eq!(
            ctxt.kind(object),
            TyKind::Dyn {
                trait_def: def(0),
                args: ctxt.empty_substs(),
                bindings: ctxt.empty_bindings(),
                regions: crate::RegionList::EMPTY,
                region: RegionKind::Erased,
            }
        );

        let int = ctxt.int_ty(IntTy::I32);
        let with_reference = ctxt.dyn_ty(def(1), ctxt.substs(&[ctxt.ref_ty(int)]));
        assert!(ctxt.contains_reference(with_reference));
        assert!(!ctxt.contains_exclusive_reference(with_reference));
        let with_exclusive = ctxt.dyn_ty(def(1), ctxt.substs(&[ctxt.mut_ref_ty(int)]));
        assert!(ctxt.contains_reference(with_exclusive));
        assert!(ctxt.contains_exclusive_reference(with_exclusive));
    }

    #[test]
    fn str_is_neither_copy_nor_sized() {
        let ctxt = TyCtxt::new();
        let str_ty = ctxt.str_ty();
        assert!(!ctxt.is_copy(str_ty));
        assert!(!ctxt.is_sized(str_ty));

        let reference = ctxt.ref_ty(str_ty);
        assert!(ctxt.is_copy(reference));
        assert!(ctxt.is_sized(reference));
    }

    #[test]
    fn inference_variables_report_unknown_classification() {
        let mut infer = crate::InferCtxt::new();
        let ctxt = TyCtxt::new();
        let var = infer.fresh_ty_var(&ctxt);
        assert!(!ctxt.is_copy(var));
        assert!(!ctxt.is_sized(var));
        assert!(!ctxt.needs_drop(var));
    }

    #[test]
    fn trivial_types_never_need_drop() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        for ty in [
            int,
            ctxt.str_ty(),
            ctxt.ref_ty(int),
            ctxt.unit_ty(),
            ctxt.never_ty(),
            ctxt.error_ty(),
        ] {
            assert!(!ctxt.needs_drop(ty));
        }
    }

    #[test]
    fn lookup_returns_only_interned_kinds() {
        let ctxt = TyCtxt::new();
        assert_eq!(ctxt.lookup(TyKind::Bool), None);
        let bool_ty = ctxt.bool_ty();
        assert_eq!(ctxt.lookup(TyKind::Bool), Some(bool_ty));
        assert_eq!(ctxt.lookup(TyKind::Error), None);
    }

    #[test]
    fn constructors_are_stable() {
        let ctxt = TyCtxt::new();
        let first = ctxt.bool_ty();
        let second = ctxt.bool_ty();
        assert_eq!(first, second);
        assert_eq!(ctxt.kind(first), TyKind::Bool);
    }

    #[test]
    fn arrays_derive_their_properties_from_the_element() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let array = ctxt.array_ty(int, 4);
        let length = crate::ConstArg::Value {
            ty: ctxt.uint_ty(crate::UintTy::Usize),
            value: crate::ConstScalar::Int(4),
        };
        assert_eq!(
            ctxt.kind(array),
            TyKind::Array {
                element: int,
                length
            }
        );
        assert_eq!(ctxt.array_parts(array), Some((int, length)));
        assert!(ctxt.is_copy(array));
        assert!(ctxt.is_sized(array));
        assert!(!ctxt.needs_drop(array));
        assert!(!ctxt.contains_reference(array));
        assert!(!ctxt.contains_exclusive_reference(array));

        let reference = ctxt.ref_ty(int);
        let references = ctxt.array_ty(reference, 2);
        assert!(ctxt.contains_reference(references));
        assert!(!ctxt.contains_exclusive_reference(references));

        let exclusive = ctxt.mut_ref_ty(int);
        let exclusives = ctxt.array_ty(exclusive, 2);
        assert!(ctxt.contains_reference(exclusives));
        assert!(ctxt.contains_exclusive_reference(exclusives));

        let str_array = ctxt.array_ty(ctxt.str_ty(), 1);
        assert!(!ctxt.is_copy(str_array));
        assert!(!ctxt.is_sized(str_array));
    }

    #[test]
    fn enum_properties_cover_every_variant() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Shape"), AdtKind::Enum);
        let int = ctxt.int_ty(IntTy::I32);
        let shared = ctxt.ref_ty(int);
        let exclusive = ctxt.mut_ref_ty(int);
        ctxt.fill_variants(
            adt,
            vec![
                VariantDef {
                    def: def(1),
                    name: interner.intern("Empty"),
                    fields: Vec::new(),
                },
                VariantDef {
                    def: def(2),
                    name: interner.intern("Shared"),
                    fields: vec![FieldDef {
                        def: def(3),
                        name: Some(interner.intern("value")),
                        ty: shared,
                    }],
                },
                VariantDef {
                    def: def(4),
                    name: interner.intern("Exclusive"),
                    fields: vec![FieldDef {
                        def: def(5),
                        name: Some(interner.intern("value")),
                        ty: exclusive,
                    }],
                },
            ],
        );

        let ty = ctxt.adt_ty(adt);
        assert!(ctxt.is_sized(ty));
        assert!(!ctxt.is_copy(ty));
        assert!(!ctxt.needs_drop(ty));
        assert!(ctxt.contains_reference(ty));
        assert!(ctxt.contains_exclusive_reference(ty));

        let variant = VariantIdx::from_u32(1).expect("small index");
        let definition = ctxt.variant(adt, variant).expect("the variant exists");
        assert_eq!(definition.fields.len(), 1);
        assert_eq!(
            ctxt.variant_field(adt, variant, definition.fields[0].def)
                .expect("the field exists")
                .ty,
            shared
        );
    }

    #[test]
    fn an_enum_is_unsized_when_any_variant_field_is_unsized() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Bad"), AdtKind::Enum);
        ctxt.fill_variants(
            adt,
            vec![VariantDef {
                def: def(1),
                name: interner.intern("Text"),
                fields: vec![FieldDef {
                    def: def(2),
                    name: Some(interner.intern("text")),
                    ty: ctxt.str_ty(),
                }],
            }],
        );
        assert!(!ctxt.is_sized(ctxt.adt_ty(adt)));
    }

    #[test]
    fn an_aggregate_is_copy_only_after_an_explicit_impl() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, ty) = struct_fields(&ctxt, &interner, "Point", 0, &[ctxt.int_ty(IntTy::I32)]);

        assert!(!ctxt.is_copy(ty));
        assert_eq!(ctxt.copy_impl(adt), None);
    }

    #[test]
    fn a_copy_impl_accepts_scalars_references_pointers_arrays_and_tuples() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);

        let (scalar_adt, scalar) = struct_fields(&ctxt, &interner, "Scalar", 0, &[int]);
        let (shared_adt, shared) =
            struct_fields(&ctxt, &interner, "Shared", 10, &[ctxt.ref_ty(int)]);
        let (pointer_adt, pointer) =
            struct_fields(&ctxt, &interner, "Pointer", 20, &[ctxt.raw_ptr_ty(int)]);
        let (array_adt, array) =
            struct_fields(&ctxt, &interner, "Array", 30, &[ctxt.array_ty(int, 3)]);
        let (tuple_adt, tuple) = struct_fields(
            &ctxt,
            &interner,
            "Pair",
            40,
            &[ctxt.tuple_ty(&[int, ctxt.bool_ty()])],
        );

        for (offset, adt) in [scalar_adt, shared_adt, pointer_adt, array_adt, tuple_adt]
            .into_iter()
            .enumerate()
        {
            assert_eq!(ctxt.set_copy_impl(adt, def(100 + offset as u32)), None);
        }

        for ty in [scalar, shared, pointer, array, tuple] {
            assert!(ctxt.is_copy(ty));
        }
    }

    #[test]
    fn a_field_that_is_not_copy_keeps_the_aggregate_moving() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, ty) = struct_fields(&ctxt, &interner, "Bad", 0, &[ctxt.str_ty()]);

        assert_eq!(ctxt.set_copy_impl(adt, def(9)), None);
        assert!(!ctxt.is_copy(ty));
    }

    #[test]
    fn an_enum_is_copy_only_when_every_variant_field_is_copy() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(def(0), interner.intern("Shape"), AdtKind::Enum);
        ctxt.fill_variants(
            adt,
            vec![
                VariantDef {
                    def: def(1),
                    name: interner.intern("Empty"),
                    fields: Vec::new(),
                },
                VariantDef {
                    def: def(2),
                    name: interner.intern("Holds"),
                    fields: vec![FieldDef {
                        def: def(3),
                        name: Some(interner.intern("value")),
                        ty: int,
                    }],
                },
            ],
        );
        let _ = ctxt.set_copy_impl(adt, def(9));
        assert!(ctxt.is_copy(ctxt.adt_ty(adt)));

        let bad = ctxt.push_adt(def(10), interner.intern("BadShape"), AdtKind::Enum);
        ctxt.fill_variants(
            bad,
            vec![VariantDef {
                def: def(11),
                name: interner.intern("Text"),
                fields: vec![FieldDef {
                    def: def(12),
                    name: Some(interner.intern("text")),
                    ty: ctxt.str_ty(),
                }],
            }],
        );
        let _ = ctxt.set_copy_impl(bad, def(13));
        assert!(!ctxt.is_copy(ctxt.adt_ty(bad)));
    }

    #[test]
    fn a_generic_aggregate_rechecks_the_fields_with_the_actual_arguments() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let param = ctxt.push_param(def(1), owner, 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);
        let (wrapper, _) = struct_fields(&ctxt, &interner, "Wrapper", 10, &[param_ty]);
        ctxt.set_generic_count(wrapper, 1);
        let _ = ctxt.set_copy_impl(wrapper, def(9));

        let wrapper_t = ctxt.adt_ty_with(wrapper, ctxt.substs(&[param_ty]));
        assert!(!ctxt.is_copy_with(wrapper_t, &ParamEnv::new()));

        let mut env = ParamEnv::new();
        env.insert(param, vec![Bound::Copy]);
        assert!(ctxt.is_copy_with(wrapper_t, &env));

        let (_, non_copy) = struct_fields(&ctxt, &interner, "NonCopy", 20, &[ctxt.str_ty()]);
        let wrapper_non_copy = ctxt.adt_ty_with(wrapper, ctxt.substs(&[non_copy]));
        assert!(!ctxt.is_copy_with(wrapper_non_copy, &env));
    }

    #[test]
    fn a_raw_pointer_field_is_copy_whatever_it_points_to() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let param = ctxt.push_param(def(1), owner, 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);
        let (wrapper, _) = struct_fields(
            &ctxt,
            &interner,
            "PointerWrapper",
            10,
            &[ctxt.raw_ptr_ty(param_ty)],
        );
        ctxt.set_generic_count(wrapper, 1);
        let _ = ctxt.set_copy_impl(wrapper, def(9));

        let ty = ctxt.adt_ty_with(wrapper, ctxt.substs(&[param_ty]));
        assert!(ctxt.is_copy_with(ty, &ParamEnv::new()));
    }

    #[test]
    fn a_recursive_raw_pointer_field_is_copy_and_terminates() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, ty) = struct_fields(&ctxt, &interner, "Node", 0, &[ctxt.int_ty(IntTy::I32)]);
        ctxt.set_field_ty(adt, 0, ctxt.raw_ptr_ty(ty));
        let _ = ctxt.set_copy_impl(adt, def(9));

        assert!(ctxt.is_copy(ty));
    }

    #[test]
    fn a_by_value_cycle_is_not_copy_and_terminates() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, ty) = struct_fields(&ctxt, &interner, "Loop", 0, &[ctxt.int_ty(IntTy::I32)]);
        ctxt.set_field_ty(adt, 0, ty);
        let _ = ctxt.set_copy_impl(adt, def(9));

        assert!(!ctxt.is_copy(ty));
    }

    #[test]
    fn the_same_aggregate_may_appear_in_sibling_fields() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (inner_adt, inner) =
            struct_fields(&ctxt, &interner, "Inner", 0, &[ctxt.int_ty(IntTy::I32)]);
        let _ = ctxt.set_copy_impl(inner_adt, def(9));
        let (pair_adt, pair) = struct_fields(&ctxt, &interner, "Pair", 10, &[inner, inner]);
        let _ = ctxt.set_copy_impl(pair_adt, def(10));

        assert!(ctxt.is_copy(pair));
        assert_eq!(
            ctxt.is_copy(pair),
            ctxt.is_copy_with(pair, &ParamEnv::new())
        );
    }

    #[test]
    fn function_pointers_are_structural_sized_and_copy() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let boolean = ctxt.bool_ty();
        let definition = crate::FnPtrDef {
            params: vec![int, boolean],
            ret: int,
            is_unsafe: false,
        };
        let first = ctxt.fn_ptr_ty(definition.clone());
        let second = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int, boolean],
            ret: int,
            is_unsafe: false,
        });
        assert_eq!(first, second, "equal signatures share one type");

        let different = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int],
            ret: int,
            is_unsafe: false,
        });
        assert_ne!(first, different, "the parameter list is part of identity");

        let unsafe_pointer = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int, boolean],
            ret: int,
            is_unsafe: true,
        });
        assert_ne!(first, unsafe_pointer, "safety is part of identity");

        assert!(ctxt.is_sized(first));
        assert!(ctxt.is_copy(first));
        assert!(!ctxt.needs_drop(first));
        assert_eq!(ctxt.fn_ptr_parts(first), Some(definition));
        assert_eq!(ctxt.fn_ptr_parts(int), None);
    }

    #[test]
    fn a_legal_tail_makes_a_custom_dst_with_recursive_metadata() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let slice = ctxt.slice_ty(int);
        let (_, ty) = struct_fields(&ctxt, &interner, "SliceBox", 0, &[int, slice]);

        assert!(ctxt.is_custom_dst(ty));
        assert!(!ctxt.is_sized(ty));
        assert!(ctxt.reference_pointee_supported(ty));
        assert_eq!(ctxt.pointer_metadata(ty), PointerMetadata::Length);
        let TyKind::Adt { adt, args, .. } = ctxt.kind(ty) else {
            panic!("the test type is an aggregate");
        };
        let tail = ctxt
            .unsized_tail(adt, args)
            .expect("the last field is a legal tail");
        assert_eq!(tail.field_index, 1);
        assert_eq!(tail.field_ty, slice);

        let (_, outer) = struct_fields(&ctxt, &interner, "Outer", 10, &[int, ty]);
        assert!(ctxt.is_custom_dst(outer));
        assert_eq!(ctxt.pointer_metadata(outer), PointerMetadata::Length);
    }

    #[test]
    fn custom_dst_metadata_follows_the_tail_kind() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(def(30), interner.intern("Box"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(130), def(30), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        let param_ty = ctxt.param_ty(param);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(31),
                    name: Some(interner.intern("head")),
                    ty: int,
                },
                FieldDef {
                    def: def(32),
                    name: Some(interner.intern("tail")),
                    ty: param_ty,
                },
            ],
        );

        let text = ctxt.adt_ty_with(adt, ctxt.substs(&[ctxt.str_ty()]));
        let slice = ctxt.adt_ty_with(adt, ctxt.substs(&[ctxt.slice_ty(int)]));
        let object = ctxt.adt_ty_with(
            adt,
            ctxt.substs(&[ctxt.dyn_ty(def(50), ctxt.empty_substs())]),
        );
        let dependent = ctxt.adt_ty_with(adt, ctxt.substs(&[param_ty]));
        assert_eq!(ctxt.pointer_metadata(text), PointerMetadata::Length);
        assert_eq!(ctxt.pointer_metadata(slice), PointerMetadata::Length);
        assert_eq!(ctxt.pointer_metadata(object), PointerMetadata::Vtable);
        assert_eq!(
            ctxt.pointer_metadata(dependent),
            PointerMetadata::Dependent(param_ty)
        );
    }

    #[test]
    fn structural_unsizing_reaches_nested_tails() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let adt = ctxt.push_adt(def(20), interner.intern("Box"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(120), def(20), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        let param_ty = ctxt.param_ty(param);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(21),
                    name: Some(interner.intern("head")),
                    ty: int,
                },
                FieldDef {
                    def: def(22),
                    name: Some(interner.intern("tail")),
                    ty: param_ty,
                },
            ],
        );
        let array = ctxt.array_ty(int, 3);
        let slice = ctxt.slice_ty(int);
        let source = ctxt.adt_ty_with(adt, ctxt.substs(&[array]));
        let target = ctxt.adt_ty_with(adt, ctxt.substs(&[slice]));
        let plan = ctxt.unsize_plan(source, target).expect("array unsizing");
        assert_eq!(plan.path, vec![1]);
        let crate::UnsizeTerminal::ArrayToSlice { length } = plan.terminal else {
            panic!("expected an array-to-slice terminal");
        };
        assert_eq!(ctxt.const_to_u64(length), Some(3));
        assert!(ctxt.unsize_plan(target, source).is_none());
        assert!(ctxt.unsize_plan(source, target).is_some());

        let object = ctxt.adt_ty_with(
            adt,
            ctxt.substs(&[ctxt.dyn_ty(def(50), ctxt.empty_substs())]),
        );
        let concrete = ctxt.adt_ty_with(adt, ctxt.substs(&[int]));
        let plan = ctxt
            .unsize_plan(concrete, object)
            .expect("the tail can become a trait object");
        assert_eq!(plan.path, vec![1]);
        assert!(matches!(
            plan.terminal,
            crate::UnsizeTerminal::ConcreteToDyn { concrete: tail, .. } if tail == int
        ));

        let wide = ctxt.array_ty(ctxt.int_ty(IntTy::I64), 3);
        let mismatched = ctxt.adt_ty_with(adt, ctxt.substs(&[wide]));
        assert!(ctxt.unsize_plan(mismatched, target).is_none());
        let text = ctxt.adt_ty_with(adt, ctxt.substs(&[ctxt.str_ty()]));
        assert!(ctxt.unsize_plan(source, text).is_none());

        let pair = ctxt.push_adt(def(40), interner.intern("PairTail"), AdtKind::Struct);
        ctxt.set_generic_count(pair, 2);
        let tail_param = ctxt.push_param(def(140), def(40), 0, interner.intern("T"));
        let head_param = ctxt.push_param(def(141), def(40), 1, interner.intern("U"));
        ctxt.set_param_sizedness(tail_param, Sizedness::MaybeUnsized);
        ctxt.fill_adt(
            pair,
            vec![
                FieldDef {
                    def: def(41),
                    name: Some(interner.intern("head")),
                    ty: ctxt.param_ty(head_param),
                },
                FieldDef {
                    def: def(42),
                    name: Some(interner.intern("tail")),
                    ty: ctxt.param_ty(tail_param),
                },
            ],
        );
        let pair_source = ctxt.adt_ty_with(pair, ctxt.substs(&[array, int]));
        let pair_target = ctxt.adt_ty_with(pair, ctxt.substs(&[slice, ctxt.int_ty(IntTy::I64)]));
        assert!(ctxt.unsize_plan(pair_source, pair_target).is_none());

        let outer = ctxt.push_adt(def(30), interner.intern("Outer"), AdtKind::Struct);
        ctxt.set_generic_count(outer, 1);
        let outer_param = ctxt.push_param(def(130), def(30), 0, interner.intern("T"));
        ctxt.set_param_sizedness(outer_param, Sizedness::MaybeUnsized);
        let outer_param_ty = ctxt.param_ty(outer_param);
        ctxt.fill_adt(
            outer,
            vec![
                FieldDef {
                    def: def(31),
                    name: Some(interner.intern("head")),
                    ty: int,
                },
                FieldDef {
                    def: def(32),
                    name: Some(interner.intern("inner")),
                    ty: ctxt.adt_ty_with(adt, ctxt.substs(&[outer_param_ty])),
                },
            ],
        );
        let outer_source = ctxt.adt_ty_with(outer, ctxt.substs(&[array]));
        let outer_target = ctxt.adt_ty_with(outer, ctxt.substs(&[slice]));
        let plan = ctxt
            .unsize_plan(outer_source, outer_target)
            .expect("nested tails unsize recursively");
        assert_eq!(plan.path, vec![1, 1]);
    }

    #[test]
    fn replacing_a_copy_impl_returns_the_previous_declaration() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, _) = struct_fields(&ctxt, &interner, "Point", 0, &[ctxt.int_ty(IntTy::I32)]);

        assert_eq!(ctxt.set_copy_impl(adt, def(9)), None);
        assert_eq!(ctxt.copy_impl(adt), Some(def(9)));
        assert_eq!(ctxt.set_copy_impl(adt, def(10)), Some(def(9)));
        assert_eq!(ctxt.copy_impl(adt), Some(def(10)));
    }

    #[test]
    fn an_associated_constant_is_indexed_by_its_declaration() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let trait_def = def(500);
        let constant = def(501);
        let int = ctxt.int_ty(IntTy::I32);
        ctxt.insert_trait_def(
            crate::TraitDef::new(
                trait_def,
                interner.intern("Limit"),
                crate::Generics::new(trait_def, None, Vec::new()),
                Vec::new(),
                Vec::new(),
            )
            .with_assoc_consts(vec![crate::AssocConstDef::new(
                constant,
                interner.intern("MAX"),
                int,
            )]),
        );

        let declaration = ctxt
            .assoc_const_def(constant)
            .expect("the declaration is registered by its own definition");
        assert_eq!(declaration.name, interner.intern("MAX"));
        assert_eq!(declaration.ty, int);
        assert_eq!(ctxt.assoc_const_trait(constant), Some(trait_def));
        assert_eq!(ctxt.assoc_const_def(def(502)), None);
        let declared = ctxt
            .trait_def(trait_def)
            .and_then(|definition| definition.assoc_const(interner.intern("MAX")).copied())
            .map(|declaration| declaration.def);
        assert_eq!(declared, Some(constant));
    }

    #[test]
    fn publishing_an_implementation_map_updates_its_record() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let trait_def = def(510);
        let impl_def = def(511);
        let self_ty = ctxt.int_ty(IntTy::I64);
        let declaration = def(512);
        let definition = def(513);
        ctxt.push_trait_impl(crate::TraitImplDef::new(
            impl_def,
            crate::TraitRef::new(trait_def, self_ty, ctxt.empty_substs()),
            crate::Generics::new(impl_def, None, Vec::new()),
            Vec::new(),
        ));

        ctxt.set_trait_impl_assoc_consts(impl_def, vec![(declaration, definition)]);

        let stored = ctxt
            .trait_impls()
            .into_iter()
            .find(|candidate| candidate.def == impl_def)
            .expect("the implementation is registered");
        assert_eq!(stored.assoc_const(declaration), Some(definition));
        assert_eq!(
            stored.assoc_const_declaration(definition),
            Some(declaration)
        );
        assert_eq!(stored.assoc_const(def(514)), None);
        let _ = interner;
    }

    /// Declares `trait Name<T> { type A; }` and returns the trait, the
    /// associated type, and the trait's `Self` parameter type.
    fn assoc_trait(
        ctxt: &TyCtxt,
        interner: &Interner,
        index: u32,
        name: &str,
    ) -> (DefId, DefId, TyId) {
        let owner = def(index);
        let self_param = ctxt.push_param(def(index + 1), owner, 0, interner.intern("Self"));
        let argument = ctxt.push_param(def(index + 2), owner, 1, interner.intern("T"));
        let assoc = def(index + 3);
        let assoc_generics = crate::Generics::new(assoc, Some(owner), Vec::new());
        ctxt.insert_generics(assoc_generics.clone());
        ctxt.insert_trait_def(
            crate::TraitDef::new(
                owner,
                interner.intern(name),
                crate::Generics::new(
                    owner,
                    None,
                    vec![
                        crate::GenericParamDef::new(
                            def(index + 1),
                            self_param,
                            interner.intern("Self"),
                            0,
                        )
                        .as_self(),
                        crate::GenericParamDef::new(
                            def(index + 2),
                            argument,
                            interner.intern("T"),
                            1,
                        ),
                    ],
                ),
                Vec::new(),
                Vec::new(),
            )
            .with_assoc_types(vec![crate::AssocTypeDef::new(
                assoc,
                interner.intern("A"),
                assoc_generics,
            )]),
        );
        (owner, assoc, ctxt.param_ty(self_param))
    }

    #[test]
    fn trait_objects_record_the_bindings_they_select() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (base, assoc, _) = assoc_trait(&ctxt, &interner, 300, "Base");
        let int = ctxt.int_ty(IntTy::I32);
        let uint = ctxt.uint_ty(UintTy::U8);
        let bindings = ctxt.bindings(&[(assoc, uint)]);
        let object = ctxt.dyn_ty_with(base, ctxt.substs(&[int]), bindings);

        assert_eq!(ctxt.dyn_bindings(object), Some(bindings));
        assert_eq!(ctxt.dyn_parts(object), Some((base, ctxt.substs(&[int]))));
        let refs = ctxt.dyn_trait_refs(object);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].bindings, bindings);
        assert_eq!(ctxt.binding_of(refs[0].bindings, assoc), Some(uint));
        assert_eq!(ctxt.dyn_bindings(int), None);
    }

    #[test]
    fn a_supertrait_binding_is_substituted_when_the_object_is_built() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (base, assoc, _) = assoc_trait(&ctxt, &interner, 400, "Base");
        let leaf = def(410);
        let leaf_self = ctxt.push_param(def(411), leaf, 0, interner.intern("Self"));
        let leaf_self_ty = ctxt.param_ty(leaf_self);
        let supertrait = crate::TraitRef::new(base, leaf_self_ty, ctxt.substs(&[leaf_self_ty]))
            .with_bindings(ctxt.bindings(&[(assoc, leaf_self_ty)]));
        ctxt.insert_trait_def(crate::TraitDef::new(
            leaf,
            interner.intern("Leaf"),
            crate::Generics::new(
                leaf,
                None,
                vec![
                    crate::GenericParamDef::new(def(411), leaf_self, interner.intern("Self"), 0)
                        .as_self(),
                ],
            ),
            vec![supertrait],
            Vec::new(),
        ));

        let object = ctxt.dyn_ty(leaf, ctxt.empty_substs());
        let refs = ctxt.dyn_trait_refs(object);
        let base_ref = refs
            .iter()
            .find(|reference| reference.trait_def == base)
            .expect("the supertrait is reachable");
        assert_eq!(base_ref.self_ty, object);
        assert_eq!(base_ref.args, ctxt.substs(&[object]));
        assert_eq!(ctxt.binding_of(base_ref.bindings, assoc), Some(object));
        assert_eq!(refs[0].bindings, crate::BindingsId::EMPTY);
    }

    #[test]
    #[should_panic(expected = "expects 1 type arguments, but received 0")]
    fn a_trait_object_rejects_the_wrong_arity() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (base, _, _) = assoc_trait(&ctxt, &interner, 500, "Base");
        let _ = ctxt.dyn_ty(base, ctxt.empty_substs());
    }

    #[test]
    fn a_relaxed_projection_is_unsized_dependent_and_a_legal_tail() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (owner, assoc, _) = assoc_trait(&ctxt, &interner, 600, "Base");
        let mut definition = ctxt.trait_def(owner).expect("the trait exists");
        definition.assoc_types[0]
            .bounds
            .push(Bound::Sized { relaxed: true });
        ctxt.insert_trait_def(definition);

        let int = ctxt.int_ty(IntTy::I32);
        let projection = ctxt.projection_ty(assoc, int, ctxt.empty_substs());
        assert_eq!(ctxt.assoc_type_trait(assoc), Some(owner));
        assert_eq!(ctxt.assoc_type_sizedness(assoc), Sizedness::MaybeUnsized);
        assert!(!ctxt.is_sized(projection));
        assert_eq!(
            ctxt.pointer_metadata(projection),
            PointerMetadata::Dependent(projection)
        );
        assert!(ctxt.is_legal_tail(projection));
        assert!(ctxt.reference_pointee_supported(projection));
        assert!(ctxt.contains_reference(projection));
        assert!(ctxt.contains_exclusive_reference(projection));
        assert!(ctxt.contains_raw_pointer(projection));
        assert!(ctxt.needs_drop(projection));
        assert!(!ctxt.is_copy(projection));
        assert_eq!(
            ctxt.projection_parts(projection),
            Some((assoc, int, ctxt.empty_substs()))
        );
    }

    #[test]
    fn a_copy_projection_is_thin_sized_and_dropless() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (owner, assoc, _) = assoc_trait(&ctxt, &interner, 700, "Base");
        let mut definition = ctxt.trait_def(owner).expect("the trait exists");
        definition.assoc_types[0].bounds.push(Bound::Copy);
        ctxt.insert_trait_def(definition);

        let int = ctxt.int_ty(IntTy::I32);
        let projection = ctxt.projection_ty(assoc, int, ctxt.empty_substs());
        assert!(ctxt.is_sized(projection));
        assert!(ctxt.is_copy(projection));
        assert!(!ctxt.needs_drop(projection));
        assert_eq!(ctxt.pointer_metadata(projection), PointerMetadata::Thin);
        assert!(!ctxt.is_legal_tail(projection));
    }
}
