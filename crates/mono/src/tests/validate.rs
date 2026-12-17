//! Validation of collected instances.

use seal_hash::FxHashMap;
use seal_index::{Idx, IndexVec};
use seal_mir::{Body, CallTarget, Rvalue, StatementKind, ValidationError};
use seal_ty::{
    CastKind, ConstArg, IntTy, NumericCastKind, RefKind, RegionKind, RegionParamId, UintTy,
};
use seal_ty::{InferTyId, Instance};

use crate::tests::support::collect_clean;
use crate::{InstanceId, MonoItem, MonoMir, MonoProgram, MonoValidationError};

fn program_with(mono: MonoMir) -> MonoProgram {
    let instance = mono.instance;
    let mut ids = FxHashMap::default();
    ids.insert(instance, InstanceId::from_usize(0));
    MonoProgram::new(crate::Collected {
        instances: IndexVec::from_raw(vec![mono]),
        ids,
        items: vec![MonoItem::Function(instance)],
        statics: Vec::new(),
        extern_statics: Vec::new(),
        const_allocations: Vec::new(),
        const_instances: Vec::new(),
        vtables: IndexVec::new(),
        vtable_ids: FxHashMap::default(),
        drop_glues: IndexVec::new(),
        drop_glue_ids: FxHashMap::default(),
    })
}

fn instance(
    program: &MonoProgram,
    name: &str,
    hir: &seal_hir::Hir,
    interner: &seal_symbol::Interner,
) -> MonoMir {
    program
        .instances()
        .iter()
        .find(|instance| crate::instance_name(hir, interner, instance.instance) == name)
        .unwrap_or_else(|| panic!("no instance named `{name}`"))
        .clone()
}

#[test]
fn a_clean_program_validates() {
    let (_fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    program.validate(&hir).expect("a clean program is valid");
}

#[test]
fn a_leftover_type_parameter_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "identity<i32>", &hir, fixture.interner());
    let owner = mono.instance.def;
    let parameter = hir
        .flattened_generics(owner)
        .first()
        .expect("identity is generic")
        .ty_param()
        .expect("a type parameter");
    mono.body.locals[Body::return_local()].ty = hir.ty_ctxt().param_ty(parameter);
    let malformed = program_with(mono);
    assert_eq!(
        malformed.validate(&hir),
        Err(MonoValidationError::TypeParameter {
            instance: mono_instance(&malformed)
        })
    );
}

#[test]
fn a_region_that_survives_monomorphization_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "identity<i32>", &hir, fixture.interner());
    let tcx = hir.ty_ctxt();
    let region = RegionKind::Param(RegionParamId::new(
        mono.instance.def,
        0,
        fixture.interner().intern("a"),
    ));
    let annotated = tcx.ref_ty_with_region(RefKind::Shared, region, tcx.int_ty(IntTy::I32));
    mono.body.locals[Body::return_local()].ty = annotated;
    let malformed = program_with(mono);
    assert_eq!(
        malformed.validate(&hir),
        Err(MonoValidationError::RegionType {
            instance: mono_instance(&malformed),
            ty: annotated,
        })
    );
}

#[test]
fn a_projection_that_survives_monomorphization_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "trait Container { type Item; func first(self: *Self) -> Self::Item; }\
         struct Bytes { value: u8 }\
         impl Container for Bytes { type Item = u8; func first(self: *Bytes) -> u8 { (*self).value } }\
         func read<T: Container>(value: *T) -> T::Item { value.first() }\
         func main() -> u8 {\
             let bytes = Bytes { value: 1 };\
             read(&bytes)\
         }",
    );
    let mut mono = instance(&program, "read<Bytes>", &hir, fixture.interner());
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Trait && fixture.symbol(data.name) == "Container"
        })
        .map(|(id, _)| id)
        .expect("the trait is declared");
    let assoc = hir
        .trait_definition(definition)
        .expect("the trait is lowered")
        .assoc_types[0]
        .def;
    // A projection that still names the parameter has no definition: this is the
    // residue monomorphization must never leave behind. A projection rooted at a
    // concrete type is resolved by its implementation and is a valid storage
    // type instead.
    let owner = mono.instance.def;
    let parameter = hir
        .flattened_generics(owner)
        .first()
        .expect("read is generic")
        .ty_param()
        .expect("a type parameter");
    let parameter_ty = hir.ty_ctxt().param_ty(parameter);
    let projection = hir
        .ty_ctxt()
        .projection_ty(assoc, parameter_ty, hir.ty_ctxt().empty_substs());
    mono.body.locals[Body::return_local()].ty = projection;
    let malformed = program_with(mono);
    let rejected = malformed.validate(&hir);
    assert!(
        matches!(rejected, Err(MonoValidationError::ProjectionType { .. })),
        "a surviving projection is rejected: {rejected:?}"
    );
}

/// A program with one specialized instance of a relaxed pointer parameter and
/// an opaque type that no source position stores.
const RELAXED_POINTER: &str = "\
    extern type Handle;\n\
    func identity<T: ?Sized>(value: *T) -> *T { value }\n\
    func main() -> i32 {\n\
        let value = 1;\n\
        let pointer = &value;\n\
        let copy = identity::<i32>(pointer);\n\
        0\n\
    }";

#[test]
fn a_relaxed_pointer_instance_validates() {
    let (_fixture, hir, _mir, program) = collect_clean(RELAXED_POINTER);
    program
        .validate(&hir)
        .expect("a specialized pointer instance is valid");
}

#[test]
fn a_surviving_dependent_pointer_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(RELAXED_POINTER);
    let mut mono = instance(&program, "identity<i32>", &hir, fixture.interner());
    let parameter = hir
        .flattened_generics(mono.instance.def)
        .first()
        .expect("identity is generic")
        .ty_param()
        .expect("a type parameter");
    let param_ty = hir.ty_ctxt().param_ty(parameter);
    mono.body.locals[Body::return_local()].ty = hir.ty_ctxt().ref_ty(param_ty);
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::DependentPointer { .. })
    ));
}

#[test]
fn an_unsized_local_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(RELAXED_POINTER);
    let mut mono = instance(&program, "identity<i32>", &hir, fixture.interner());
    mono.body.locals[Body::return_local()].ty = hir.ty_ctxt().str_ty();
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::UnsizedValue { .. })
    ));
}

#[test]
fn a_safe_reference_to_an_opaque_type_is_rejected() {
    let (_fixture, hir, _mir, program) = collect_clean(RELAXED_POINTER);
    let (definition, name) = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| matches!(data.kind, seal_def::DefKind::OpaqueType))
        .map(|(id, data)| (id, data.name))
        .expect("the opaque type is declared");
    let mut mono = instance(&program, "identity<i32>", &hir, _fixture.interner());
    let opaque = hir.ty_ctxt().opaque_ty(definition, name);
    mono.body.locals[Body::return_local()].ty = hir.ty_ctxt().ref_ty(opaque);
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::OpaqueReference { .. })
    ));
}

#[test]
fn a_leftover_inference_variable_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "identity<i32>", &hir, fixture.interner());
    mono.body.locals[Body::return_local()].ty = hir
        .ty_ctxt()
        .infer_ty(InferTyId::from_u32(0).expect("zero is representable"));
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::Body(
            ValidationError::InferredType { .. }
        ))
    ));
}

#[test]
fn a_cast_survives_monomorphization_with_its_kind() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func convert<T>(value: i32, extra: T) -> i64 { value as i64 }\
         func main() -> i64 { convert(1, 2) }",
    );
    let mono = instance(&program, "convert<i32>", &hir, fixture.interner());
    let Rvalue::Cast { kind, from, to, .. } = cast_in(&mono.body) else {
        panic!("the instance contains a cast");
    };
    assert_eq!(*kind, CastKind::Numeric(NumericCastKind::IntToInt));
    let text = |ty| {
        hir.ty_ctxt()
            .display_with(ty, fixture.interner())
            .to_string()
    };
    assert_eq!(text(*from), "i32");
    assert_eq!(text(*to), "i64");
}

/// Returns the first cast rvalue of a body.
fn cast_in(body: &Body) -> &Rvalue {
    body.blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: rvalue @ Rvalue::Cast { .. },
                ..
            } => Some(rvalue),
            _ => None,
        })
        .expect("the body contains a cast")
}

#[test]
fn a_cast_with_a_type_parameter_endpoint_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func convert<T>(value: i32, extra: T) -> i64 { value as i64 }\
         func main() -> i64 { convert(1, 2) }",
    );
    let mut mono = instance(&program, "convert<i32>", &hir, fixture.interner());
    let owner = mono.instance.def;
    let parameter = hir
        .flattened_generics(owner)
        .first()
        .expect("convert is generic")
        .ty_param()
        .expect("a type parameter");
    let param_ty = hir.ty_ctxt().param_ty(parameter);
    let mut found = false;
    for statement in mono
        .body
        .blocks
        .iter_mut()
        .flat_map(|block| block.statements.iter_mut())
    {
        if let StatementKind::Assign {
            rvalue: Rvalue::Cast { from, .. },
            ..
        } = &mut statement.kind
        {
            *from = param_ty;
            found = true;
        }
    }
    assert!(found, "the instance contains a cast");
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::Body(
            ValidationError::CastTypeNotConcrete { .. }
        ))
    ));
}

#[test]
fn a_symbolic_call_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "main", &hir, fixture.interner());
    let target = first_call_target(&mut mono);
    let CallTarget::Direct {
        instance,
        parameters,
    } = *target
    else {
        panic!("main calls directly");
    };
    *target = CallTarget::TraitMethod {
        instance,
        parameters,
    };
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::SymbolicCall { .. })
    ));
}

#[test]
fn an_unknown_callee_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "main", &hir, fixture.interner());
    let target = first_call_target(&mut mono);
    let CallTarget::Direct {
        instance,
        parameters,
    } = *target
    else {
        panic!("main calls directly");
    };
    *target = CallTarget::Direct {
        instance: Instance::new(instance.def, hir.ty_ctxt().empty_substs()),
        parameters,
    };
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::UnknownInstance { .. })
    ));
}

#[test]
fn a_mismatched_argument_list_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<T>(value: T) -> T { value }\
         func main() -> i32 { identity(1) }",
    );
    let mut mono = instance(&program, "main", &hir, fixture.interner());
    let target = first_call_target(&mut mono);
    let CallTarget::Direct {
        instance,
        parameters,
    } = *target
    else {
        panic!("main calls directly");
    };
    *target = CallTarget::Direct {
        instance,
        parameters: parameters + 1,
    };
    let malformed = program_with(mono);
    assert!(matches!(
        malformed.validate(&hir),
        Err(MonoValidationError::Body(
            ValidationError::CallArityMismatch { .. }
        ))
    ));
}

#[test]
fn a_leftover_const_parameter_is_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<const N: usize>() -> usize { N }\
         func main() -> usize { identity::<3>() }",
    );
    let mut mono = instance(&program, "identity<3>", &hir, fixture.interner());
    let owner = mono.instance.def;
    let param = hir
        .flattened_generics(owner)
        .iter()
        .find_map(|generic| generic.const_param())
        .expect("identity has a const parameter");
    let tcx = hir.ty_ctxt();
    let symbolic = tcx.array_ty_with(tcx.uint_ty(UintTy::U8), ConstArg::Param(param));
    mono.body.locals[Body::return_local()].ty = symbolic;
    let malformed = program_with(mono);
    assert_eq!(
        malformed.validate(&hir),
        Err(MonoValidationError::TypeParameter {
            instance: mono_instance(&malformed)
        })
    );
}

#[test]
fn leftover_const_holes_inferences_and_expressions_are_rejected() {
    let (fixture, hir, _mir, program) = collect_clean(
        "func identity<const N: usize>() -> usize { N }\n\
         func main() -> usize { identity::<3>() }",
    );
    let owner = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Function && fixture.symbol(data.name) == "identity"
        })
        .map(|(id, _)| id)
        .expect("identity is declared");
    let tcx = hir.ty_ctxt();
    let usize_ty = tcx.uint_ty(UintTy::Usize);
    let u8_ty = tcx.uint_ty(UintTy::U8);
    let cases = [
        (ConstArg::Hole { ty: usize_ty }, "hole", true),
        (
            ConstArg::Infer(seal_ty::ConstInferId::from_usize(0)),
            "inference",
            true,
        ),
        (
            ConstArg::Unevaluated {
                def: owner,
                args: tcx.empty_substs(),
            },
            "unevaluated expression",
            false,
        ),
        (
            ConstArg::Param(
                hir.flattened_generics(owner)
                    .iter()
                    .find_map(|generic| generic.const_param())
                    .expect("identity has a const parameter"),
            ),
            "const parameter",
            false,
        ),
    ];
    for (argument, name, inference) in cases {
        let mut mono = instance(&program, "identity<3>", &hir, fixture.interner());
        mono.body.locals[Body::return_local()].ty = tcx.array_ty_with(u8_ty, argument);
        let malformed = program_with(mono);
        let error = malformed
            .validate(&hir)
            .expect_err("a leftover const argument must be rejected");
        if inference {
            assert!(
                matches!(
                    error,
                    MonoValidationError::InferenceVariable { .. }
                        | MonoValidationError::Body(ValidationError::InferredType { .. })
                ),
                "a leftover {name} maps to an inference error: {error:?}"
            );
        } else {
            assert!(
                matches!(error, MonoValidationError::TypeParameter { .. }),
                "a leftover {name} maps to a parameter error: {error:?}"
            );
        }
    }
}

/// Returns the first call target in a mutable body.
fn first_call_target(mono: &mut MonoMir) -> &mut CallTarget {
    for block in &mut mono.body.blocks {
        for statement in &mut block.statements {
            let StatementKind::Assign { rvalue, .. } = &mut statement.kind else {
                continue;
            };
            if let Rvalue::Call { target, .. } = rvalue {
                return target;
            }
        }
    }
    panic!("the body has no call")
}

/// Returns the only instance in a constructed program.
fn mono_instance(program: &MonoProgram) -> Instance {
    program
        .instances()
        .iter()
        .next()
        .expect("the program has one instance")
        .instance
}
