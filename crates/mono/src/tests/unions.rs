//! Union instantiation during monomorphization.

use seal_hir::Hir;
use seal_mir::{AggregateKind, Projection, Rvalue, StatementKind};
use seal_ty::TyKind;

use super::support::{Fixture, collect_clean, names};
use crate::{MonoMir, MonoProgram, instance_name};

fn instance_named<'a>(
    fixture: &Fixture,
    hir: &Hir,
    program: &'a MonoProgram,
    name: &str,
) -> &'a MonoMir {
    for instance in program.instances() {
        if instance_name(hir, fixture.interner(), instance.instance) == name {
            return instance;
        }
    }
    panic!("no instance named `{name}`");
}

fn union_aggregate(body: &seal_mir::Body) -> (&AggregateKind, &seal_ty::SubstsId) {
    body.blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue:
                    Rvalue::Aggregate {
                        kind: kind @ AggregateKind::Union { args, .. },
                        ..
                    },
                ..
            } => Some((kind, args)),
            _ => None,
        })
        .expect("the body builds a union")
}

#[test]
fn a_generic_union_aggregate_is_instantiated() {
    let (fixture, hir, _mir, program) = collect_clean(
        "union Slot<T: Copy> { value: T } \
         func main() -> u32 { \
           let slot: Slot<u32> = Slot { value: 7u32 }; \
           unsafe { slot.value } \
         }",
    );
    let body = &instance_named(&fixture, &hir, &program, "main").body;
    let (_, args) = union_aggregate(body);
    let tcx = hir.ty_ctxt();
    let args: Vec<_> = tcx
        .substs_args(*args)
        .iter()
        .filter_map(|arg| match *arg {
            seal_ty::GenericArg::Type(ty) => Some(tcx.kind(ty)),
            seal_ty::GenericArg::Const(_) => None,
        })
        .collect();
    assert!(
        matches!(args.as_slice(), [TyKind::Uint(_)]),
        "the union argument is concrete after monomorphization, got {args:?}"
    );
}

#[test]
fn a_union_field_projection_survives_monomorphization() {
    let (fixture, hir, _mir, program) = collect_clean(
        "union Slot<T: Copy> { value: T } \
         func first<T: Copy>(slot: Slot<T>) -> T { \
           unsafe { slot.value } \
         } \
         func main() -> u32 { first(Slot { value: 7u32 }) }",
    );
    let collected = names(&fixture, &hir, &program);
    let first = collected
        .iter()
        .find(|name| name.starts_with("first"))
        .unwrap_or_else(|| panic!("no `first` instance, have {collected:?}"));
    let body = &instance_named(&fixture, &hir, &program, first).body;
    let projected = body
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .any(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: Rvalue::Use(operand),
                ..
            } => operand.place().is_some_and(|place| {
                place
                    .projections
                    .iter()
                    .any(|projection| matches!(projection, Projection::UnionField(_)))
            }),
            _ => false,
        });
    assert!(
        projected,
        "the monomorphized body still projects the union field"
    );
}

#[test]
fn a_union_of_a_copy_parameter_accepts_a_copy_argument() {
    let (fixture, hir, _mir, program) = collect_clean(
        "union Slot<T: Copy> { value: T } \
         func main() -> u32 { \
           let slot = Slot { value: 7u32 }; \
           unsafe { slot.value } \
         }",
    );
    let body = &instance_named(&fixture, &hir, &program, "main").body;
    let (kind, args) = union_aggregate(body);
    let AggregateKind::Union { adt, .. } = kind else {
        panic!("expected a union aggregate");
    };
    assert_eq!(hir.ty_ctxt().substs_args(*args).len(), 1);
    assert!(hir.adt(*adt).is_some());
}
