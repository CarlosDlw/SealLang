//! The compiler-provided propagation protocol and its HIR expression.

use seal_def::DefKind;
use seal_index::Idx;
use seal_ty::{TraitMethodReceiver, TyKind, VariantIdx};

use crate::{ControlFlowVariant, ExprKind, Hir, Protocol, ProtocolMethod};

use super::support::{Fixture, assert_invariants, function, lower_clean, tail};

fn trait_definition(hir: &Hir, protocol: Protocol) -> seal_ty::TraitDef {
    hir.trait_definition(hir.protocol_trait(protocol))
        .expect("protocol trait has a semantic definition")
}

fn parameter(hir: &Hir, generics: &seal_ty::Generics, index: usize) -> seal_ty::TyId {
    hir.ty_ctxt()
        .param_ty(generics.params[index].ty_param().expect("type parameter"))
}

#[test]
fn control_flow_has_break_and_continue_payloads() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let defs = hir.control_flow_defs();
    let aggregate = hir.ty_ctxt().adt(defs.adt());

    assert_eq!(hir.definitions().kind(defs.enum_def()), DefKind::Enum);
    assert_eq!(
        fixture.symbol(hir.definitions().name(defs.enum_def())),
        "ControlFlow"
    );
    assert!(aggregate.is_enum());
    assert_eq!(aggregate.generic_count, 2);
    assert_eq!(aggregate.variants.len(), 2);

    let generics = hir
        .generics(defs.enum_def())
        .expect("ControlFlow declares its generic parameters");
    assert_eq!(generics.params.len(), 2);
    assert!(!generics.params[0].is_self);
    assert!(!generics.params[1].is_self);
    assert_eq!(fixture.symbol(generics.params[0].name), "B");
    assert_eq!(fixture.symbol(generics.params[1].name), "C");

    for (index, variant) in ControlFlowVariant::ALL.into_iter().enumerate() {
        let name = fixture.interner.intern(variant.name());
        assert_eq!(
            hir.variant(defs.enum_def(), name),
            Some(VariantIdx::from_usize(index))
        );
        let definition = aggregate
            .variant_by_name(name)
            .expect("the variant is present");
        assert_eq!(definition.def, defs.variant(variant));
        assert_eq!(definition.fields.len(), 1);
        assert_eq!(definition.fields[0].def, defs.field(variant));
        assert_eq!(definition.fields[0].name, None);
        assert_eq!(
            hir.definitions().kind(definition.fields[0].def),
            DefKind::Field
        );
        let expected = parameter(&hir, &generics, index);
        assert_eq!(definition.fields[0].ty, expected);
        assert!(hir.is_builtin_def(definition.def));
        assert!(hir.is_builtin_def(definition.fields[0].def));
    }

    let constructed = hir
        .ty_ctxt()
        .control_flow_ty(parameter(&hir, &generics, 0), parameter(&hir, &generics, 1));
    let TyKind::Adt { adt, args, .. } = hir.ty_ctxt().kind(constructed) else {
        panic!("ControlFlow constructor must produce an aggregate type");
    };
    assert_eq!(adt, defs.adt());
    assert_eq!(
        hir.ty_ctxt().type_args(args),
        vec![parameter(&hir, &generics, 0), parameter(&hir, &generics, 1)]
    );
}

#[test]
fn try_and_from_residual_have_the_locked_signatures() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");

    let try_definition = trait_definition(&hir, Protocol::Try);
    assert_eq!(fixture.symbol(try_definition.name), Protocol::Try.name());
    assert_eq!(try_definition.generics.params.len(), 3);
    assert!(try_definition.generics.params[0].is_self);
    let branch = try_definition
        .method(fixture.interner.intern("branch"))
        .expect("Try declares branch");
    assert_eq!(
        branch.receiver,
        Some(TraitMethodReceiver { reference: None })
    );
    assert!(branch.signature.params.is_empty());
    assert_eq!(hir.try_branch_method(), branch.def);
    assert_eq!(
        hir.protocol_method_of(branch.def),
        Some((Protocol::Try, ProtocolMethod::Branch))
    );
    match hir.ty_ctxt().kind(branch.signature.ret) {
        TyKind::Adt { adt, args, .. } => {
            assert_eq!(adt, hir.control_flow_adt());
            assert_eq!(
                hir.ty_ctxt().type_args(args),
                vec![
                    parameter(&hir, &try_definition.generics, 2),
                    parameter(&hir, &try_definition.generics, 1)
                ],
                "branch returns ControlFlow<Residual, Output>"
            );
        }
        other => panic!("branch must return ControlFlow, got {other:?}"),
    }

    let from_residual_definition = trait_definition(&hir, Protocol::FromResidual);
    assert_eq!(
        fixture.symbol(from_residual_definition.name),
        Protocol::FromResidual.name()
    );
    assert_eq!(from_residual_definition.generics.params.len(), 2);
    assert!(from_residual_definition.generics.params[0].is_self);
    let from_residual = from_residual_definition
        .method(fixture.interner.intern("from_residual"))
        .expect("FromResidual declares from_residual");
    assert_eq!(from_residual.receiver, None);
    assert_eq!(from_residual.signature.params.len(), 1);
    assert_eq!(
        from_residual.signature.params[0],
        parameter(&hir, &from_residual_definition.generics, 1)
    );
    assert_eq!(
        from_residual.signature.ret,
        parameter(&hir, &from_residual_definition.generics, 0)
    );
    assert_eq!(hir.from_residual_method(), from_residual.def);
    assert_eq!(
        hir.protocol_method_of(from_residual.def),
        Some((Protocol::FromResidual, ProtocolMethod::FromResidual))
    );
}

#[test]
fn try_trait_references_use_the_installed_declarations() {
    let (_fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let unit = hir.ty_ctxt().unit_ty();
    let try_ref = hir.ty_ctxt().try_trait_ref(unit, unit, unit);
    assert_eq!(try_ref.trait_def, hir.try_trait());
    assert_eq!(hir.ty_ctxt().type_args(try_ref.args), vec![unit, unit]);
    let from_ref = hir.ty_ctxt().from_residual_trait_ref(unit, unit);
    assert_eq!(from_ref.trait_def, hir.from_residual_trait());
    assert_eq!(hir.ty_ctxt().type_args(from_ref.args), vec![unit]);
}

#[test]
fn a_source_trait_cannot_redeclare_a_propagation_trait() {
    for source in ["trait Try { }", "trait FromResidual { }"] {
        let fixture = Fixture::new(source);
        let _ = fixture.lower();
        fixture.expect("E2066", "reserved");
        assert_eq!(fixture.codes(), ["E2066"], "source: {source}");
    }
}

#[test]
fn a_source_declaration_cannot_redeclare_control_flow() {
    for source in [
        "struct ControlFlow { value: i32 }",
        "enum ControlFlow { Value }",
        "type ControlFlow = i32;",
        "trait ControlFlow { }",
    ] {
        let fixture = Fixture::new(source);
        let _ = fixture.lower();
        fixture.expect("E2118", "built-in type");
        assert_eq!(fixture.codes(), ["E2118"], "source: {source}");
    }
}

#[test]
fn one_try_implementation_per_self_type_is_enforced() {
    let fixture = Fixture::new(
        "struct Carrier { value: i32 } \
         impl Try<i32, i32> for Carrier { \
             func branch(self: Carrier) -> ControlFlow<i32, i32> { ControlFlow::Break(0) } \
         } \
         impl Try<i64, i32> for Carrier { \
             func branch(self: Carrier) -> ControlFlow<i32, i64> { ControlFlow::Break(0) } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2117", "more than one `Try` implementation");
    assert_eq!(fixture.codes(), ["E2117"]);
}

#[test]
fn two_identical_try_implementations_are_still_a_propagation_error() {
    let fixture = Fixture::new(
        "struct Carrier { value: i32 } \
         impl Try<i32, i32> for Carrier { \
             func branch(self: Carrier) -> ControlFlow<i32, i32> { ControlFlow::Break(0) } \
         } \
         impl Try<i32, i32> for Carrier { \
             func branch(self: Carrier) -> ControlFlow<i32, i32> { ControlFlow::Break(0) } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2117", "more than one `Try` implementation");
    fixture.expect("E2021", "already implemented");
}

#[test]
fn try_is_not_rejected_as_a_sequence_protocol() {
    let fixture = Fixture::new("impl Try<i32, i32> for [i32; 2] {}");
    let _ = fixture.lower();
    assert!(
        !fixture.codes().iter().any(|code| code == "E2067"),
        "the sequence rule must not cover propagation: {:?}",
        fixture.codes()
    );
}

#[test]
fn different_concrete_self_types_may_each_implement_try() {
    let (fixture, hir) = lower_clean(
        "struct First { value: i32 } \
         struct Second { value: i32 } \
         impl Try<i32, i32> for First { \
             func branch(self: First) -> ControlFlow<i32, i32> { ControlFlow::Break(0) } \
         } \
         impl Try<i32, i32> for Second { \
             func branch(self: Second) -> ControlFlow<i32, i32> { ControlFlow::Break(0) } \
         }",
    );
    let try_trait = hir.try_trait();
    let implementations: Vec<_> = hir
        .trait_impls()
        .into_iter()
        .filter(|implementation| implementation.trait_ref.trait_def == try_trait)
        .collect();
    assert_eq!(implementations.len(), 2);
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn the_hir_try_node_keeps_its_operand_and_question_span() {
    let fixture = Fixture::new("func main(value: i32) -> i32 { value? }");
    let hir = fixture.lower();
    assert_invariants(&fixture, &hir);
    let (_, body) = function(&fixture, &hir, "main");
    let id = tail(body);
    let ExprKind::Try {
        operand,
        question_span,
    } = body.expr(id).kind.clone()
    else {
        panic!("expected a try expression, got {:?}", body.expr(id).kind);
    };
    assert!(matches!(body.expr(operand).kind, ExprKind::Path { .. }));
    assert_eq!(
        question_span.hi().to_usize() - question_span.lo().to_usize(),
        1
    );
    assert!(fixture.file.contains_span(question_span));
    let span = body.expr(id).span;
    assert!(span.lo().to_usize() < question_span.lo().to_usize());
    assert_eq!(span.hi(), question_span.hi());
}

#[test]
fn from_residual_accepts_several_residuals_for_one_destination() {
    let (_fixture, hir) = lower_clean(
        "struct Destination { value: i32 } \
         impl FromResidual<i32> for Destination { \
             func from_residual(value: i32) -> Destination { Destination { value: value } } \
         } \
         impl FromResidual<i64> for Destination { \
             func from_residual(value: i64) -> Destination { Destination { value: 0 } } \
         }",
    );
    assert_eq!(hir.trait_impls().len(), 2);
}
