//! Tests for projection normalization.

use seal_def::DefId;
use seal_symbol::Interner;

use crate::generics::{
    AssocTypeDef, Bound, GenericParamDef, Generics, ParamEnv, TraitDef, TraitImplDef, TraitRef,
};
use crate::normalize::MAX_NORMALIZE_DEPTH;
use crate::{AdtKind, NormalizeStatus, TyCtxt, TyId};

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("test definitions are small")
}

/// A test trait with an implicit `Self` and the requested associated types.
struct TraitInfo {
    def: DefId,
    self_ty: TyId,
    assoc: Vec<DefId>,
}

fn declare_trait(
    ctxt: &TyCtxt,
    interner: &Interner,
    index: u32,
    name: &str,
    assoc_names: &[&str],
) -> TraitInfo {
    let owner = def(index);
    let self_param = ctxt.push_param(def(index + 1), owner, 0, interner.intern("Self"));
    let generics = Generics::new(
        owner,
        None,
        vec![
            GenericParamDef::new(def(index + 1), self_param, interner.intern("Self"), 0).as_self(),
        ],
    );
    let mut declarations = Vec::new();
    let mut assoc = Vec::new();
    for (offset, assoc_name) in assoc_names.iter().enumerate() {
        let assoc_def = def(index + 2 + offset as u32);
        let assoc_generics = Generics::new(assoc_def, Some(owner), Vec::new());
        ctxt.insert_generics(assoc_generics.clone());
        declarations.push(AssocTypeDef::new(
            assoc_def,
            interner.intern(assoc_name),
            assoc_generics,
        ));
        assoc.push(assoc_def);
    }
    ctxt.insert_trait_def(
        TraitDef::new(
            owner,
            interner.intern(name),
            generics,
            Vec::new(),
            Vec::new(),
        )
        .with_assoc_types(declarations),
    );
    TraitInfo {
        def: owner,
        self_ty: ctxt.param_ty(self_param),
        assoc,
    }
}

/// Registers an implementation with no generic parameters.
fn implement(ctxt: &TyCtxt, index: u32, trait_def: DefId, self_ty: TyId, assoc: &[(DefId, TyId)]) {
    let owner = def(index);
    let generics = Generics::new(owner, None, Vec::new());
    ctxt.insert_generics(generics.clone());
    ctxt.push_trait_impl(
        TraitImplDef::new(
            owner,
            TraitRef::new(trait_def, self_ty, ctxt.empty_substs()),
            generics,
            Vec::new(),
        )
        .with_assoc_types(assoc.to_vec()),
    );
}

/// Builds a struct with no fields, used as a distinct self type.
fn unit_struct(ctxt: &TyCtxt, interner: &Interner, index: u32, name: &str) -> TyId {
    let adt = ctxt.push_adt(def(index), interner.intern(name), AdtKind::Struct);
    ctxt.fill_adt(adt, Vec::new());
    ctxt.adt_ty(adt)
}

#[test]
fn a_concrete_implementation_resolves() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    implement(&ctxt, 100, info.def, int, &[(info.assoc[0], uint)]);

    let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(
        normalized,
        crate::Normalized {
            ty: uint,
            status: NormalizeStatus::Resolved,
        }
    );
}

#[test]
fn a_blanket_implementation_substitutes_its_argument() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);

    let wrapper_def = def(200);
    let wrapper = ctxt.push_adt(wrapper_def, interner.intern("Wrapper"), AdtKind::Struct);
    ctxt.set_generic_count(wrapper, 1);
    let param = ctxt.push_param(def(201), wrapper_def, 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    ctxt.fill_adt(
        wrapper,
        vec![crate::FieldDef {
            def: def(202),
            name: Some(interner.intern("value")),
            ty: param_ty,
        }],
    );
    let generics = Generics::new(
        def(203),
        None,
        vec![GenericParamDef::new(
            def(201),
            param,
            interner.intern("T"),
            0,
        )],
    );
    ctxt.insert_generics(generics.clone());
    ctxt.push_trait_impl(
        TraitImplDef::new(
            def(203),
            TraitRef::new(
                info.def,
                ctxt.adt_ty_with(wrapper, ctxt.substs(&[param_ty])),
                ctxt.empty_substs(),
            ),
            generics,
            Vec::new(),
        )
        .with_assoc_types(vec![(info.assoc[0], param_ty)]),
    );

    let holder = ctxt.adt_ty_with(wrapper, ctxt.substs(&[int]));
    let projection = ctxt.projection_ty(info.assoc[0], holder, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, int);
    assert_eq!(normalized.status, NormalizeStatus::Resolved);
}

#[test]
fn a_bound_with_a_binding_resolves() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    let param = ctxt.push_param(def(300), def(301), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let bindings = ctxt.bindings(&[(info.assoc[0], uint)]);

    let mut env = ParamEnv::new();
    env.insert(
        param,
        vec![Bound::Trait(
            TraitRef::new(info.def, param_ty, ctxt.empty_substs()).with_bindings(bindings),
        )],
    );

    let projection = ctxt.projection_ty(info.assoc[0], param_ty, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &env);
    assert_eq!(normalized.ty, uint);
    assert_eq!(normalized.status, NormalizeStatus::Resolved);
    assert_eq!(ctxt.normalize(int, &env), crate::Normalized::resolved(int));
}

#[test]
fn a_bound_without_a_binding_is_rigid() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let param = ctxt.push_param(def(300), def(301), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let mut env = ParamEnv::new();
    env.insert(
        param,
        vec![Bound::Trait(TraitRef::new(
            info.def,
            param_ty,
            ctxt.empty_substs(),
        ))],
    );

    let projection = ctxt.projection_ty(info.assoc[0], param_ty, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &env);
    assert_eq!(normalized.ty, projection);
    assert_eq!(normalized.status, NormalizeStatus::Rigid);
}

#[test]
fn a_parameter_without_the_bound_is_missing() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let param = ctxt.push_param(def(300), def(301), 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let projection = ctxt.projection_ty(info.assoc[0], param_ty, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, projection);
    assert_eq!(normalized.status, NormalizeStatus::Missing);
}

#[test]
fn a_concrete_type_without_an_implementation_is_missing() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, projection);
    assert_eq!(normalized.status, NormalizeStatus::Missing);
}

#[test]
fn a_concrete_and_a_blanket_implementation_are_ambiguous() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    implement(&ctxt, 100, info.def, int, &[(info.assoc[0], uint)]);

    let blanket = def(400);
    let param = ctxt.push_param(def(401), blanket, 0, interner.intern("T"));
    let param_ty = ctxt.param_ty(param);
    let generics = Generics::new(
        blanket,
        None,
        vec![GenericParamDef::new(
            def(401),
            param,
            interner.intern("T"),
            0,
        )],
    );
    ctxt.insert_generics(generics.clone());
    ctxt.push_trait_impl(
        TraitImplDef::new(
            blanket,
            TraitRef::new(info.def, param_ty, ctxt.empty_substs()),
            generics,
            Vec::new(),
        )
        .with_assoc_types(vec![(info.assoc[0], uint)]),
    );

    let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, projection);
    assert_eq!(normalized.status, NormalizeStatus::Ambiguous);
}

#[test]
fn a_trait_object_binding_resolves() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    let bindings = ctxt.bindings(&[(info.assoc[0], uint)]);
    let object = ctxt.dyn_ty_with(info.def, ctxt.empty_substs(), bindings);

    let projection = ctxt.projection_ty(info.assoc[0], object, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, uint);
    assert_eq!(normalized.status, NormalizeStatus::Resolved);
}

#[test]
fn a_supertrait_binding_survives_instantiation() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let base = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let sub = declare_trait(&ctxt, &interner, 10, "Sub", &[]);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    let bindings = ctxt.bindings(&[(base.assoc[0], uint)]);

    let mut definition = ctxt.trait_def(sub.def).expect("the sub trait exists");
    definition.supertraits =
        vec![TraitRef::new(base.def, sub.self_ty, ctxt.empty_substs()).with_bindings(bindings)];
    ctxt.insert_trait_def(definition);

    let object = ctxt.dyn_ty(sub.def, ctxt.empty_substs());
    let projection = ctxt.projection_ty(base.assoc[0], object, ctxt.empty_substs());
    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.ty, uint);
    assert_eq!(normalized.status, NormalizeStatus::Resolved);
}

#[test]
fn a_self_referential_definition_is_ambiguous() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
    implement(&ctxt, 100, info.def, int, &[(info.assoc[0], projection)]);

    let normalized = ctxt.normalize(projection, &ParamEnv::new());
    assert_eq!(normalized.status, NormalizeStatus::Ambiguous);
}

#[test]
fn a_chain_deeper_than_the_limit_is_ambiguous() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let depth = MAX_NORMALIZE_DEPTH + 8;
    let types: Vec<TyId> = (0..depth)
        .map(|index| unit_struct(&ctxt, &interner, 1000 + index as u32, "Node"))
        .collect();
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    for (index, ty) in types.iter().enumerate() {
        let definition = match types.get(index + 1) {
            Some(next) => ctxt.projection_ty(info.assoc[0], *next, ctxt.empty_substs()),
            None => uint,
        };
        implement(
            &ctxt,
            2000 + index as u32,
            info.def,
            *ty,
            &[(info.assoc[0], definition)],
        );
    }

    let first = ctxt.projection_ty(info.assoc[0], types[0], ctxt.empty_substs());
    let normalized = ctxt.normalize(first, &ParamEnv::new());
    assert_eq!(normalized.status, NormalizeStatus::Ambiguous);
}

#[test]
fn a_type_without_projections_is_returned_unchanged() {
    let ctxt = TyCtxt::new();
    let int = ctxt.int_ty(crate::IntTy::I32);
    let types = [
        int,
        ctxt.bool_ty(),
        ctxt.unit_ty(),
        ctxt.ref_ty(int),
        ctxt.raw_mut_ptr_ty(int),
        ctxt.array_ty(int, 3),
        ctxt.slice_ty(int),
        ctxt.tuple_ty(&[int, ctxt.bool_ty()]),
        ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int],
            ret: int,
            is_unsafe: false,
        }),
    ];
    for ty in types {
        let normalized = ctxt.normalize(ty, &ParamEnv::new());
        assert_eq!(normalized.ty, ty);
        assert_eq!(normalized.status, NormalizeStatus::Resolved);
    }
}

#[test]
fn a_projection_inside_a_composite_type_is_rewritten() {
    let ctxt = TyCtxt::new();
    let interner = Interner::new();
    let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
    let int = ctxt.int_ty(crate::IntTy::I32);
    let uint = ctxt.uint_ty(crate::UintTy::U8);
    implement(&ctxt, 100, info.def, int, &[(info.assoc[0], uint)]);

    let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
    let pointer = ctxt.ref_ty(projection);
    let normalized = ctxt.normalize(pointer, &ParamEnv::new());
    assert_eq!(normalized.ty, ctxt.ref_ty(uint));
    assert_eq!(normalized.status, NormalizeStatus::Resolved);

    let shallow = ctxt.normalize_shallow(pointer, &ParamEnv::new());
    assert_eq!(shallow.ty, pointer);
    let one_level = ctxt.normalize_shallow(projection, &ParamEnv::new());
    assert_eq!(one_level.ty, uint);
}

#[test]
fn normalization_is_idempotent_and_deterministic() {
    fn build() -> (TyCtxt, Interner, TyId, TyId) {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let info = declare_trait(&ctxt, &interner, 0, "Tr", &["A"]);
        let int = ctxt.int_ty(crate::IntTy::I32);
        let uint = ctxt.uint_ty(crate::UintTy::U8);
        implement(&ctxt, 100, info.def, int, &[(info.assoc[0], uint)]);
        let projection = ctxt.projection_ty(info.assoc[0], int, ctxt.empty_substs());
        (ctxt, interner, projection, uint)
    }

    let (first, _interner, projection, uint) = build();
    let once = first.normalize(projection, &ParamEnv::new());
    let twice = first.normalize(once.ty, &ParamEnv::new());
    assert_eq!(once, twice);

    let (second, _interner, other_projection, _uint) = build();
    let again = second.normalize(other_projection, &ParamEnv::new());
    assert_eq!(again.ty, uint);
    assert_eq!(again.status, NormalizeStatus::Resolved);
}
