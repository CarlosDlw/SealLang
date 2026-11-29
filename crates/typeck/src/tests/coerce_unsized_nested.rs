//! Nested and terminal-shape coverage for owning unsizing.

use super::support::{check_clean, check_errors, function, tail};
use crate::results::Coercion;

const WRAPPERS: &str = "\
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle {
  radius: i32,
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius }
}

struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}
";

fn assert_owning_coercion(source: &str) {
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "convert");
    assert!(
        matches!(
            results.coercion(body, tail(body)),
            Some(Coercion::CoerceUnsized { .. })
        ),
        "expected an owning unsizing coercion"
    );
}

#[test]
fn a_nested_custom_dst_tail_unsizes() {
    assert_owning_coercion(&format!(
        "{WRAPPERS}\
         func convert(value: Owner<SliceBox<[i32; 3]>>) -> Owner<SliceBox<[i32]>> {{\
           value\
         }}"
    ));
}

#[test]
fn nested_pointer_wrapper_instantiations_unsize() {
    let source = format!(
        "{WRAPPERS}\
         struct Holder<T: ?Sized> {{ value: T }}\
         impl CoerceUnsized<Holder<Ptr<dyn Shape>>> for Holder<Ptr<Circle>> {{}}\
         func convert(value: Holder<Ptr<Circle>>) -> Holder<Ptr<dyn Shape>> {{\
           value\
         }}"
    );
    assert_owning_coercion(&source);
}

#[test]
fn a_generic_pointee_unsizes_through_its_bound() {
    assert_owning_coercion(&format!(
        "{WRAPPERS}\
         func convert<T: Shape>(value: Owner<T>) -> Owner<dyn Shape> {{ value }}"
    ));
}

#[test]
fn an_associated_source_pointee_normalizes_before_the_plan() {
    assert_owning_coercion(&format!(
        "{WRAPPERS}\
         trait Pick {{\
           type Item;\
         }}\
         struct CirclePick {{}}\
         impl Pick for CirclePick {{ type Item = Circle; }}\
         type PickedCircle = <CirclePick as Pick>::Item;\n\
         func convert(value: Owner<PickedCircle>) -> Owner<dyn Shape> {{\
           value\
         }}"
    ));
}

#[test]
fn an_associated_target_pointee_normalizes_before_the_plan() {
    assert_owning_coercion(&format!(
        "{WRAPPERS}\
         trait ObjectPick {{\
           type Item: ?Sized;\
         }}\
         struct ShapePick {{}}\
         impl ObjectPick for ShapePick {{ type Item = dyn Shape; }}\
         type PickedObject = <ShapePick as ObjectPick>::Item;\n\
         func convert(value: Owner<Circle>) -> Owner<PickedObject> {{\
           value\
         }}"
    ));
}

#[test]
fn an_owning_path_beyond_the_depth_limit_is_e3136() {
    let mut source = String::from(
        "struct W0<T: ?Sized> { raw: *raw mut T }\n\
         impl<T: ?Sized, U: ?Sized> CoerceUnsized<W0<U>> for W0<T> {}\n",
    );
    for index in 1..=17 {
        source.push_str(&format!(
            "struct W{index}<T: ?Sized> {{ inner: W{previous}<T> }}\n\
             impl<T: ?Sized, U: ?Sized> CoerceUnsized<W{index}<U>> for W{index}<T> {{}}\n",
            previous = index - 1
        ));
    }
    source.push_str("func convert(value: W17<[i32; 3]>) -> W17<[i32]> { value }");

    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3136", "exceeds 16 levels");
}
