//! Collection of associated-constant instances.
//!
//! A read of an associated constant is not a definition plus empty arguments: the
//! implementation that supplies the initializer is chosen from the concrete self
//! type, and its own arguments become the instance's arguments. These tests pin
//! which instance a read produces, that repeated reads produce one entry, and
//! that discovery order does not depend on hash iteration.

use seal_def::DefId;
use seal_hir::Hir;

use crate::MonoProgram;

use super::support::{Fixture, collect_clean};

/// Returns the definition named `name` whose parent is named `parent`.
fn member(fixture: &Fixture, hir: &Hir, parent: &str, name: &str) -> DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            fixture.symbol(data.name) == name
                && data
                    .parent
                    .is_some_and(|owner| fixture.symbol(hir.definitions().name(owner)) == parent)
        })
        .map(|(def, _)| def)
        .unwrap_or_else(|| panic!("no `{parent}::{name}` in the fixture"))
}

/// Returns the trait's declaration of `name`.
///
/// An implementation's definition shares the name, so the parent is what tells
/// them apart: the declaration's parent is the trait, the definition's parent is
/// the impl block.
fn declaration(fixture: &Fixture, hir: &Hir, trait_name: &str, name: &str) -> DefId {
    let trait_def = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Trait && fixture.symbol(data.name) == trait_name
        })
        .map(|(def, _)| def)
        .unwrap_or_else(|| panic!("no trait named `{trait_name}` in the fixture"));
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.parent == Some(trait_def) && fixture.symbol(data.name) == name)
        .map(|(def, _)| def)
        .unwrap_or_else(|| panic!("`{trait_name}` does not declare `{name}`"))
}

/// Returns the rendered name of every collected constant instance.
fn const_names(fixture: &Fixture, hir: &Hir, program: &MonoProgram) -> Vec<String> {
    program
        .const_instances()
        .iter()
        .map(|instance| crate::instance_name(hir, fixture.interner(), *instance))
        .collect()
}

/// Returns the rendered arguments of every collected constant instance.
fn const_arguments(fixture: &Fixture, hir: &Hir, program: &MonoProgram) -> Vec<Vec<String>> {
    program
        .const_instances()
        .iter()
        .map(|instance| {
            hir.ty_ctxt()
                .substs_args(instance.args)
                .into_iter()
                .map(|argument| {
                    hir.ty_ctxt()
                        .display_with(argument, fixture.interner())
                        .to_string()
                })
                .collect()
        })
        .collect()
}

#[test]
fn a_read_of_an_inherent_constant_collects_its_definition() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const ZERO: i32 = 0; } \
        func main() -> i32 { Counter::ZERO }";
    let (fixture, hir, _, program) = collect_clean(source);
    let zero = member(&fixture, &hir, "Counter", "ZERO");
    assert_eq!(program.const_instances().len(), 1);
    assert_eq!(program.const_instances()[0].def, zero);
    assert!(
        const_arguments(&fixture, &hir, &program)[0].is_empty(),
        "a non-generic implementation supplies no arguments"
    );
}

#[test]
fn a_module_constant_read_collects_no_instance() {
    // A module constant has exactly one value and no arguments, so evaluation
    // already produced it and no instance has to be evaluated.
    let source = "const LIMIT: i32 = 3; func main() -> i32 { LIMIT }";
    let (fixture, hir, _, program) = collect_clean(source);
    assert!(
        program.const_instances().is_empty(),
        "collected {:?}",
        const_names(&fixture, &hir, &program)
    );
}

#[test]
fn a_generic_implementation_collects_one_instance_per_argument() {
    let source = "\
        trait Bits { const SIZE: usize; } \
        impl<T> Bits for T { const SIZE: usize = size_of::<T>(); } \
        func main() -> i32 { \
            <u8 as Bits>::SIZE as i32 * 10 + <u32 as Bits>::SIZE as i32 \
        }";
    let (fixture, hir, _, program) = collect_clean(source);
    let declared = declaration(&fixture, &hir, "Bits", "SIZE");
    assert_eq!(
        const_arguments(&fixture, &hir, &program),
        vec![vec!["u8".to_owned()], vec!["u32".to_owned()]],
        "each concrete self type is its own instance"
    );
    for instance in program.const_instances() {
        assert_ne!(
            instance.def, declared,
            "the implementation defines the initializer"
        );
        assert!(
            hir.body_of(instance.def).is_some(),
            "the selected definition carries the body that ran"
        );
    }
}

#[test]
fn repeated_reads_of_one_instance_collect_it_once() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const ZERO: i32 = 0; } \
        func first() -> i32 { Counter::ZERO } \
        func second() -> i32 { Counter::ZERO } \
        func main() -> i32 { first() + second() }";
    let (fixture, hir, _, program) = collect_clean(source);
    assert_eq!(
        const_names(&fixture, &hir, &program),
        vec!["ZERO".to_owned()]
    );
}

#[test]
fn an_inherited_default_is_the_declaration_instance() {
    let source = "\
        trait Bits { const MAX: u8 = 255; } \
        impl<T> Bits for T {} \
        func main() -> i32 { <u8 as Bits>::MAX as i32 }";
    let (fixture, hir, _, program) = collect_clean(source);
    let declared = declaration(&fixture, &hir, "Bits", "MAX");
    assert_eq!(program.const_instances().len(), 1);
    assert_eq!(
        program.const_instances()[0].def,
        declared,
        "an implementation that inherits the default repeats the declaration"
    );
    assert_eq!(
        const_arguments(&fixture, &hir, &program),
        vec![vec!["u8".to_owned()]]
    );
}

#[test]
fn an_inherited_default_uses_the_trait_arguments() {
    // The default body is declared with `[Self, T]` as its parameters, so the
    // instance carries the self type first and the trait's arguments after it.
    let source = "\
        trait Keep<T> { const VALUE: T; const FALLBACK: T = Self::VALUE; } \
        impl Keep<i32> for u8 { const VALUE: i32 = 1; } \
        func main() -> i32 { <u8 as Keep<i32>>::FALLBACK }";
    let (fixture, hir, _, program) = collect_clean(source);
    let arguments = const_arguments(&fixture, &hir, &program);
    assert!(
        arguments.contains(&vec!["u8".to_owned(), "i32".to_owned()]),
        "the default carries the trait reference arguments, got {arguments:?}"
    );
}

#[test]
fn a_read_through_a_parameter_waits_for_the_instance() {
    // A generic body records the projection with its parameter as the self type;
    // only an instantiation selects the implementation.
    let source = "\
        trait Bits { const SIZE: usize; } \
        impl<T> Bits for T { const SIZE: usize = size_of::<T>(); } \
        func read<T: Bits>() -> usize { T::SIZE } \
        func main() -> i32 { 0 }";
    let (fixture, hir, _, program) = collect_clean(source);
    assert!(
        program.const_instances().is_empty(),
        "no body instantiates `read`, so nothing selects an implementation, got {:?}",
        const_names(&fixture, &hir, &program)
    );
}

#[test]
fn a_projection_of_a_parameter_becomes_concrete_when_read() {
    // `read::<u8>` reaches the constant through its instance, so exactly one
    // instance is collected and its self type is the concrete argument.
    let source = "\
        trait Bits { const SIZE: usize; } \
        impl<T> Bits for T { const SIZE: usize = size_of::<T>(); } \
        func read<T: Bits>() -> usize { T::SIZE } \
        func main() -> i32 { read::<u8>() as i32 }";
    let (fixture, hir, _, program) = collect_clean(source);
    assert_eq!(
        const_arguments(&fixture, &hir, &program),
        vec![vec!["u8".to_owned()]]
    );
}

#[test]
fn collection_order_is_deterministic() {
    let source = "\
        trait Bits { const SIZE: usize; } \
        impl<T> Bits for T { const SIZE: usize = size_of::<T>(); } \
        struct Keep<T> { value: T } \
        impl<T> Keep<T> { const FIRST: i32 = 1; } \
        func main() -> i32 { \
            <u8 as Bits>::SIZE as i32 + <u16 as Bits>::SIZE as i32 \
                + Keep::<u8>::FIRST + Keep::<u16>::FIRST \
        }";
    let (fixture, hir, _, first) = collect_clean(source);
    let (_, _, second) = fixture.lower();
    assert_eq!(
        const_names(&fixture, &hir, &first),
        const_names(&fixture, &hir, &second),
        "two collections of one program agree"
    );
}

#[test]
fn a_read_of_an_unimplemented_trait_reports_the_missing_implementation() {
    let source = "\
        trait Bits { const SIZE: usize; } \
        struct Counter { hits: i32 } \
        func main() -> i32 { <Counter as Bits>::SIZE as i32 }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect(
        "E7009",
        "no implementation of `Bits` for `Counter` provides the associated constant `SIZE`",
    );
}
