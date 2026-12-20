//! HIR-facing facade over the type context's trait proof search.

use seal_hash::FxHashMap;
use seal_ty::{ParamEnv, ParamTyId, TraitRef, TyId};

use crate::Hir;

pub use seal_ty::trait_solver::Proof;

/// Matches a type template against a concrete type, binding template params.
pub fn match_type(
    hir: &Hir,
    pattern: TyId,
    actual: TyId,
    mapping: &mut FxHashMap<ParamTyId, TyId>,
) -> bool {
    seal_ty::trait_solver::match_type(hir.ty_ctxt(), pattern, actual, mapping)
}

/// Shared state for one top-level proof.
pub struct Solver<'a> {
    inner: seal_ty::trait_solver::Solver<'a>,
}

impl<'a> Solver<'a> {
    /// Creates a solver over `hir` and the caller's parameter environment.
    pub fn new(
        hir: &'a Hir,
        env: &'a ParamEnv,
        evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
        cache: &'a mut FxHashMap<TraitRef, Proof>,
    ) -> Self {
        Self {
            inner: seal_ty::trait_solver::Solver::new(hir.ty_ctxt(), env, evaluator, cache),
        }
    }

    /// Proves `goal`, using and updating the cache.
    pub fn prove(&mut self, goal: TraitRef, depth: usize) -> Proof {
        self.inner.prove(goal, depth)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::{DiagCtxt, SilentEmitter};
    use seal_span::{FileName, SourceMap};
    use seal_symbol::Interner;
    use seal_ty::{IntTy, ParamEnv, TraitRef, TyId};

    use super::{Proof, Solver};
    use crate::Hir;

    fn lower(source: &str) -> (Hir, Interner) {
        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("test source registers");
        let file = map.file(id).expect("registered file exists");
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&map));
        let interner = Interner::new();
        let lexed = seal_lexer::lex(&file, &dcx, &interner);
        let ast = seal_parser::parse(&lexed, &dcx, &interner);
        let hir = Hir::lower(&ast, &dcx, &interner);
        (hir, interner)
    }

    fn object(hir: &Hir, interner: &Interner, name: &str, args: &[TyId]) -> TyId {
        let trait_def = hir
            .trait_def(interner.intern(name))
            .unwrap_or_else(|| panic!("trait `{name}` was not lowered"));
        hir.ty_ctxt().dyn_ty(trait_def, hir.ty_ctxt().substs(args))
    }

    fn goal(hir: &Hir, interner: &Interner, name: &str, object: TyId, args: &[TyId]) -> TraitRef {
        let trait_def = hir
            .trait_def(interner.intern(name))
            .unwrap_or_else(|| panic!("trait `{name}` was not lowered"));
        TraitRef::new(trait_def, object, hir.ty_ctxt().substs(args))
    }

    fn prove(hir: &Hir, goal: TraitRef) -> Proof {
        let env = ParamEnv::new();
        let mut cache = seal_hash::FxHashMap::default();
        Solver::new(hir, &env, None, &mut cache).prove(goal, 0)
    }

    #[test]
    fn dyn_object_proves_principal_and_super_traits() {
        let (hir, interner) = lower("trait Base {} trait Child: Base {} trait Missing {}");
        let object = object(&hir, &interner, "Child", &[]);

        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Child", object, &[])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Base", object, &[])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Missing", object, &[])),
            Proof::Missing
        );
    }

    #[test]
    fn dyn_diamond_supertraits_are_not_ambiguous() {
        let (hir, interner) = lower(
            "trait Root {} trait Left: Root {} trait Right: Root {} trait Leaf: Left + Right {}",
        );
        let object = object(&hir, &interner, "Leaf", &[]);
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Root", object, &[])),
            Proof::Proven
        );
    }

    #[test]
    fn dyn_goals_keep_distinct_trait_arguments() {
        let (hir, interner) =
            lower("trait Convert<T> {} trait Both: Convert<i32> + Convert<bool> {}");
        let object = object(&hir, &interner, "Both", &[]);
        let tcx = hir.ty_ctxt();
        let int = tcx.int_ty(IntTy::I32);
        let bool_ty = tcx.bool_ty();
        let byte = tcx.uint_ty(seal_ty::UintTy::U8);

        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[int])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[bool_ty])),
            Proof::Proven
        );
        assert_eq!(
            prove(&hir, goal(&hir, &interner, "Convert", object, &[byte])),
            Proof::Missing
        );
    }
}
