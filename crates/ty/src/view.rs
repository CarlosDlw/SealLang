//! The type questions an interpreter asks of the program it runs.
//!
//! The live compiler owns a [`TyCtxt`], whose caches are interior-mutable and
//! therefore not shareable across threads. A frozen program holds the same
//! answers in a context it owns behind a lock, so one frozen program can serve
//! every worker at once. Both implement this trait, and a consumer asks only
//! through it: the answers are the same whether the run is inline or away from
//! the lowering pass.
//!
//! The methods are the ones an executing program needs and nothing more:
//! reading a type's kind and aggregate, the tuple and substitution shapes, the
//! drop answers, the sizedness, and the constructors a run builds values with.
//! Interning a type still happens in the context the run was handed, which is
//! what keeps the ids a run produces consistent within that run.

use seal_def::DefId;

use crate::{
    AdtDef, AdtId, ConstArg, GenericArg, IntTy, SubstsId, TraitImplDef, TraitRef, TupleId, TyCtxt,
    TyId, TyKind, UintTy, VariantIdx,
};

/// The type questions a run may ask.
pub trait TypeView {
    /// What the type is.
    fn kind(&self, ty: TyId) -> TyKind;

    /// The declaration of one aggregate.
    fn adt(&self, adt: AdtId) -> AdtDef;

    /// Whether a value of `ty` needs to be dropped.
    fn needs_drop(&self, ty: TyId) -> bool;

    /// The method a value of `adt` runs when it is dropped.
    fn drop_method(&self, adt: AdtId) -> Option<DefId>;

    /// How many elements a tuple has.
    fn tuple_len(&self, tuple: TupleId) -> usize;

    /// The element at `index`, when the tuple has one.
    fn tuple_element(&self, tuple: TupleId, index: usize) -> Option<TyId>;

    /// Every element of a tuple.
    fn tuple_elements(&self, tuple: TupleId) -> Vec<TyId>;

    /// Interns a list of type arguments as one substitution.
    fn substs(&self, args: &[TyId]) -> SubstsId;

    /// Interns a list of mixed generic arguments as one substitution.
    fn generic_substs(&self, args: &[GenericArg]) -> SubstsId;

    /// The mixed arguments of one substitution.
    fn substs_args(&self, substs: SubstsId) -> Vec<GenericArg>;

    /// Resolves a concrete const argument to an array length.
    fn const_to_u64(&self, argument: ConstArg) -> Option<u64>;

    /// Substitutes a const argument's parameter through `substs`.
    fn substitute_const(&self, argument: ConstArg, substs: SubstsId) -> ConstArg;

    /// The empty substitution.
    fn empty_substs(&self) -> SubstsId;

    /// The unsigned integer of a given width.
    fn uint_ty(&self, uint: UintTy) -> TyId;

    /// The signed integer of a given width.
    fn int_ty(&self, int: IntTy) -> TyId;

    /// `()`, the type a call that produces nothing returns.
    fn unit_ty(&self) -> TyId;

    /// `str`.
    fn str_ty(&self) -> TyId;

    /// A slice of `element`.
    fn slice_ty(&self, element: TyId) -> TyId;

    /// A raw pointer to `pointee`.
    fn raw_ptr_ty(&self, pointee: TyId) -> TyId;

    /// Whether a value of `ty` has a size known at compile time.
    fn is_sized(&self, ty: TyId) -> bool;

    /// Whether a value of `ty` is copied rather than moved.
    fn is_copy_with(&self, ty: TyId, env: &crate::ParamEnv) -> bool;

    /// Selects the unique implementation whose header unifies with `trait_ref`.
    fn select_trait_impl(&self, trait_ref: TraitRef) -> Option<(TraitImplDef, Vec<GenericArg>)>;

    /// Substitutes a type's generic arguments.
    fn substitute(&self, ty: TyId, substs: SubstsId) -> TyId;

    /// Resolves the types a substitution can settle.
    fn normalize(&self, ty: TyId, env: &crate::ParamEnv) -> crate::Normalized;

    /// Resolves types and evaluates closed const expressions through
    /// `evaluator`, when one is available.
    fn normalize_with_const(
        &self,
        ty: TyId,
        env: &crate::ParamEnv,
        evaluator: Option<&dyn crate::ConstEvaluator>,
    ) -> crate::Normalized {
        let _ = evaluator;
        self.normalize(ty, env)
    }

    /// Normalizes one const argument through `evaluator` when it is available.
    fn normalize_const_arg(
        &self,
        argument: ConstArg,
        env: &crate::ParamEnv,
        evaluator: Option<&dyn crate::ConstEvaluator>,
    ) -> ConstArg {
        let _ = (env, evaluator);
        argument
    }

    /// The placeholder type a failed question answers with.
    fn error_ty(&self) -> TyId;

    /// The type of one field of `adt`, with its regions applied.
    fn field_ty_with_regions(
        &self,
        adt: AdtId,
        args: SubstsId,
        regions: crate::RegionList,
        def: DefId,
    ) -> Option<TyId>;

    /// The instantiated type of one struct field.
    fn field_ty(&self, adt: AdtId, args: SubstsId, def: DefId) -> Option<TyId>;

    /// The instantiated type of one enum variant's field.
    fn variant_field_ty(
        &self,
        adt: AdtId,
        args: SubstsId,
        variant: VariantIdx,
        def: DefId,
    ) -> Option<TyId>;

    /// The unsized tail an aggregate ends with, when it ends with one.
    fn unsized_tail(&self, adt: AdtId, args: SubstsId) -> Option<crate::UnsizedTail>;

    /// The type of the aggregate `adt` with `args` applied.
    fn adt_ty_with(&self, adt: AdtId, args: SubstsId) -> TyId;

    /// What a pointer to `pointee` carries besides its address.
    fn pointer_metadata(&self, pointee: TyId) -> crate::PointerMetadata;

    /// Whether `ty` is an aggregate whose tail is unsized.
    fn is_custom_dst(&self, ty: TyId) -> bool;

    /// The concrete type behind a projection, when it is settled.
    fn concrete_definition(&self, ty: TyId) -> Option<TyId>;

    /// Erases every region from a type.
    ///
    /// A region is a contract about loans that no machine value carries, so the
    /// monomorphization boundary keeps the type and drops the contract.
    fn erase_regions(&self, ty: TyId) -> TyId;

    /// Substitutes, normalizes, and erases every region.
    ///
    /// The body a run executes names types, not contracts, so this is what an
    /// instance's arguments do to a template body.
    fn specialize(&self, ty: TyId, substs: SubstsId) -> TyId {
        let substituted = self.substitute(ty, substs);
        let normalized = self.normalize(substituted, &crate::ParamEnv::new()).ty;
        self.erase_regions(normalized)
    }
}

/// The live context answers every question from its own tables.
impl TypeView for TyCtxt {
    fn kind(&self, ty: TyId) -> TyKind {
        TyCtxt::kind(self, ty)
    }

    fn adt(&self, adt: AdtId) -> AdtDef {
        TyCtxt::adt(self, adt)
    }

    fn needs_drop(&self, ty: TyId) -> bool {
        TyCtxt::needs_drop(self, ty)
    }

    fn drop_method(&self, adt: AdtId) -> Option<DefId> {
        TyCtxt::drop_method(self, adt)
    }

    fn tuple_len(&self, tuple: TupleId) -> usize {
        TyCtxt::tuple_len(self, tuple)
    }

    fn tuple_element(&self, tuple: TupleId, index: usize) -> Option<TyId> {
        TyCtxt::tuple_element(self, tuple, index)
    }

    fn tuple_elements(&self, tuple: TupleId) -> Vec<TyId> {
        TyCtxt::tuple_elements(self, tuple)
    }

    fn substs(&self, args: &[TyId]) -> SubstsId {
        TyCtxt::substs(self, args)
    }

    fn generic_substs(&self, args: &[GenericArg]) -> SubstsId {
        TyCtxt::generic_substs(self, args)
    }

    fn substs_args(&self, substs: SubstsId) -> Vec<GenericArg> {
        TyCtxt::substs_args(self, substs)
    }

    fn const_to_u64(&self, argument: ConstArg) -> Option<u64> {
        TyCtxt::const_to_u64(self, argument)
    }

    fn substitute_const(&self, argument: ConstArg, substs: SubstsId) -> ConstArg {
        TyCtxt::substitute_const(self, argument, substs)
    }

    fn empty_substs(&self) -> SubstsId {
        TyCtxt::empty_substs(self)
    }

    fn uint_ty(&self, uint: UintTy) -> TyId {
        TyCtxt::uint_ty(self, uint)
    }

    fn int_ty(&self, int: IntTy) -> TyId {
        TyCtxt::int_ty(self, int)
    }

    fn unit_ty(&self) -> TyId {
        TyCtxt::unit_ty(self)
    }

    fn str_ty(&self) -> TyId {
        TyCtxt::str_ty(self)
    }

    fn slice_ty(&self, element: TyId) -> TyId {
        TyCtxt::slice_ty(self, element)
    }

    fn raw_ptr_ty(&self, pointee: TyId) -> TyId {
        TyCtxt::raw_ptr_ty(self, pointee)
    }

    fn is_sized(&self, ty: TyId) -> bool {
        TyCtxt::is_sized(self, ty)
    }

    fn is_copy_with(&self, ty: TyId, env: &crate::ParamEnv) -> bool {
        TyCtxt::is_copy_with(self, ty, env)
    }

    fn select_trait_impl(&self, trait_ref: TraitRef) -> Option<(TraitImplDef, Vec<GenericArg>)> {
        TyCtxt::select_trait_impl(self, trait_ref)
    }

    fn substitute(&self, ty: TyId, substs: SubstsId) -> TyId {
        TyCtxt::substitute(self, ty, substs)
    }

    fn error_ty(&self) -> TyId {
        TyCtxt::error_ty(self)
    }

    fn field_ty_with_regions(
        &self,
        adt: AdtId,
        args: SubstsId,
        regions: crate::RegionList,
        def: DefId,
    ) -> Option<TyId> {
        TyCtxt::field_ty_with_regions(self, adt, args, regions, def)
    }

    fn field_ty(&self, adt: AdtId, args: SubstsId, def: DefId) -> Option<TyId> {
        TyCtxt::field_ty(self, adt, args, def)
    }

    fn variant_field_ty(
        &self,
        adt: AdtId,
        args: SubstsId,
        variant: VariantIdx,
        def: DefId,
    ) -> Option<TyId> {
        TyCtxt::variant_field_ty(self, adt, args, variant, def)
    }

    fn unsized_tail(&self, adt: AdtId, args: SubstsId) -> Option<crate::UnsizedTail> {
        TyCtxt::unsized_tail(self, adt, args)
    }

    fn adt_ty_with(&self, adt: AdtId, args: SubstsId) -> TyId {
        TyCtxt::adt_ty_with(self, adt, args)
    }

    fn pointer_metadata(&self, pointee: TyId) -> crate::PointerMetadata {
        TyCtxt::pointer_metadata(self, pointee)
    }

    fn is_custom_dst(&self, ty: TyId) -> bool {
        TyCtxt::is_custom_dst(self, ty)
    }

    fn concrete_definition(&self, ty: TyId) -> Option<TyId> {
        TyCtxt::concrete_definition(self, ty)
    }

    fn normalize(&self, ty: TyId, env: &crate::ParamEnv) -> crate::Normalized {
        TyCtxt::normalize(self, ty, env)
    }

    fn normalize_with_const(
        &self,
        ty: TyId,
        env: &crate::ParamEnv,
        evaluator: Option<&dyn crate::ConstEvaluator>,
    ) -> crate::Normalized {
        TyCtxt::normalize_with_const(self, ty, env, evaluator)
    }

    fn normalize_const_arg(
        &self,
        argument: ConstArg,
        env: &crate::ParamEnv,
        evaluator: Option<&dyn crate::ConstEvaluator>,
    ) -> ConstArg {
        TyCtxt::normalize_const_arg(self, argument, env, evaluator)
    }

    fn erase_regions(&self, ty: TyId) -> TyId {
        TyCtxt::erase_regions(self, ty)
    }
}
