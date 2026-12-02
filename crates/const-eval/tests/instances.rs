//! Evaluation of associated-constant instances.
//!
//! An associated constant has one value per instance: the initializer that ran
//! belongs to the implementation the self type selected, with that
//! implementation's arguments. These tests pin the value, the table it is filed
//! under, and the dependency edges a later pass reads.

mod support;

use seal_const_eval::ConstValue;
use seal_ty::Instance;

#[test]
fn an_implementation_value_is_filed_under_its_instance() {
    let fixture = support::Fixture::compile(
        "\
         trait Limit { const MAX: i32; }\n\
         struct Counter { hits: i32 }\n\
         impl Limit for Counter { const MAX: i32 = 42; }\n",
    );
    let instance = fixture.read_instance("Limit", "MAX", "Counter");
    let program = fixture.evaluate_instances(&[instance]);
    assert!(matches!(
        program.instance_value(instance),
        Some(ConstValue::Int { bits: 42, .. })
    ));
    assert_eq!(
        program.const_value(instance),
        program.instance_value(instance),
        "the reference lookup reaches the instance value"
    );
}

#[test]
fn a_module_constant_is_not_filed_under_an_instance() {
    let fixture = support::Fixture::compile("const LIMIT: i32 = 7;");
    let limit = fixture.definition("LIMIT");
    let program = fixture.evaluate_instances(&[]);
    assert!(
        program
            .instance_value(Instance::new(limit, fixture.hir.ty_ctxt().empty_substs()))
            .is_none(),
        "a module constant keeps its definition table"
    );
    assert!(
        program
            .const_value(Instance::new(limit, fixture.hir.ty_ctxt().empty_substs()))
            .is_some(),
        "the reference lookup falls back to the definition value"
    );
}

#[test]
fn an_inherited_default_is_evaluated_for_the_implementation() {
    let fixture = support::Fixture::compile(
        "\
         trait Limit { const MAX: i32; const MIN: i32 = Self::MAX; }\n\
         struct Counter { hits: i32 }\n\
         impl Limit for Counter { const MAX: i32 = 9; }\n",
    );
    let instance = fixture.read_instance("Limit", "MIN", "Counter");
    let program = fixture.evaluate_instances(&[instance]);
    assert!(matches!(
        program.instance_value(instance),
        Some(ConstValue::Int { bits: 9, .. })
    ));
}

#[test]
fn a_constant_that_reads_another_one_records_the_dependency() {
    let fixture = support::Fixture::compile(
        "\
         trait Limit { const MAX: i32; const TWICE: i32 = Self::MAX * 2; }\n\
         struct Counter { hits: i32 }\n\
         impl Limit for Counter { const MAX: i32 = 21; }\n",
    );
    let maximum = fixture.read_instance("Limit", "MAX", "Counter");
    let twice = fixture.read_instance("Limit", "TWICE", "Counter");
    let program = fixture.evaluate_instances(&[maximum, twice]);
    assert!(matches!(
        program.instance_value(twice),
        Some(ConstValue::Int { bits: 42, .. })
    ));
    let dependencies = program.instance_dependencies(twice);
    assert_eq!(
        dependencies.len(),
        1,
        "one read was recorded: {dependencies:?}"
    );
    assert_eq!(
        dependencies[0].target, maximum.def,
        "the edge names the implementation the default read"
    );
}

#[test]
fn evaluating_an_instance_again_keeps_the_value() {
    let fixture = support::Fixture::compile(
        "\
         trait Limit { const MAX: i32; }\n\
         struct Counter { hits: i32 }\n\
         impl Limit for Counter { const MAX: i32 = 5; }\n",
    );
    let instance = fixture.read_instance("Limit", "MAX", "Counter");
    let first = fixture.evaluate_instances(&[instance]);
    assert!(
        first.instance_value(instance).is_some(),
        "the first pass produced the value"
    );
    let second = fixture.evaluate_instances(&[instance]);
    assert_eq!(
        first.instance_value(instance),
        second.instance_value(instance),
        "a repeated pass does not change the value"
    );
}
