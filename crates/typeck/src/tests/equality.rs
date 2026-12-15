//! Equality operators through `PartialEq`.
//!
//! A type with an implementation compares through it; every other type keeps
//! the structural rule. These tests read the record the type checker leaves for
//! lowering, because the operator's only visible effect is the call it makes.

use super::support::{Fixture, check_core_clean, expect_ty, expr_ty, function, tail};

/// The standard-library declarations the operator looks up.
///
/// The fixture compiles as the reserved `core` package, which is where the
/// compiler accepts the trait from.
const CORE_CMP: &str = "\
public trait PartialEq {\n\
  func eq(self: *Self, other: *Self) -> bool;\n\
  func ne(self: *Self, other: *Self) -> bool { !self.eq(other) }\n\
}\n\
public trait Eq: PartialEq {}\n";

#[test]
fn an_implementation_requires_its_supertrait() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl Eq for Point {{}}\n"
    );
    let fixture = Fixture::new(&source);
    let _ = fixture.check_in_package("core", 64);
    fixture.expect("E3153", "requires `PartialEq`");
}

#[test]
fn a_concrete_supertrait_implementation_satisfies_the_obligation() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
         }}\n\
         impl Eq for Point {{}}\n"
    );
    let (fixture, _hir, _results) = check_core_clean(&source);
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn an_implementation_is_called_by_the_operator() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
         }}\n\
         impl Eq for Point {{}}\n\
         func same(left: Point, right: Point) -> bool {{ left == right }}\n"
    );
    let (fixture, hir, results) = check_core_clean(&source);
    let (_, body) = function(&fixture, &hir, "same");
    let comparison = tail(body);
    expect_ty(&hir, expr_ty(&results, body, comparison), "bool");
    assert!(
        results.equality(body, comparison).is_some(),
        "an implemented type compares through its implementation"
    );
}

#[test]
fn an_implementation_that_declares_ne_is_called_directly() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
           func ne(self: *Point, other: *Point) -> bool {{ !((*self).x == (*other).x) }}\n\
         }}\n\
         impl Eq for Point {{}}\n\
         func different(left: Point, right: Point) -> bool {{ left != right }}\n"
    );
    let (fixture, hir, results) = check_core_clean(&source);
    let (_, body) = function(&fixture, &hir, "different");
    let comparison = tail(body);
    let call = results
        .equality(body, comparison)
        .expect("`!=` reaches the implementation");
    assert!(!call.negate, "the declared `ne` answers directly");
}

#[test]
fn an_implementation_without_ne_negates_eq() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
         }}\n\
         impl Eq for Point {{}}\n\
         func different(left: Point, right: Point) -> bool {{ left != right }}\n"
    );
    let (fixture, hir, results) = check_core_clean(&source);
    let (_, body) = function(&fixture, &hir, "different");
    let comparison = tail(body);
    let call = results
        .equality(body, comparison)
        .expect("`!=` reaches the implementation");
    assert!(call.negate, "an inherited `ne` negates `eq`");
}

#[test]
fn a_type_without_an_implementation_compares_structurally() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Pair {{ left: i32, right: i32 }}\n\
         func same(first: Pair, second: Pair) -> bool {{ first == second }}\n"
    );
    let (fixture, hir, results) = check_core_clean(&source);
    let (_, body) = function(&fixture, &hir, "same");
    assert!(
        results.equality(body, tail(body)).is_none(),
        "a type without an implementation keeps the structural comparison"
    );
}

#[test]
fn a_parameter_with_the_bound_compares_through_it() {
    let source = format!(
        "{CORE_CMP}\n\
         func same<T: PartialEq>(left: *T, right: *T) -> bool {{ *left == *right }}\n"
    );
    let (fixture, hir, results) = check_core_clean(&source);
    let (_, body) = function(&fixture, &hir, "same");
    let comparison = tail(body);
    let call = results
        .equality(body, comparison)
        .expect("the bound provides the comparison");
    assert_eq!(call.call.method.arg_tys.len(), 1);
}

#[test]
fn a_parameter_without_the_bound_is_rejected() {
    let source = format!(
        "{CORE_CMP}\n\
         func same<T>(left: *T, right: *T) -> bool {{ *left == *right }}\n"
    );
    let fixture = Fixture::new(&source);
    let _ = fixture.check_in_package("core", 64);
    fixture.expect("E3041", "type parameter");
}

#[test]
fn an_implementation_outside_core_does_not_change_the_operator() {
    // A package may declare its own `PartialEq`; only the reserved `core`
    // declaration drives the operator, so this type compares structurally.
    let source = "\
public trait PartialEq {\n\
  func eq(self: *Self, other: *Self) -> bool;\n\
}\n\
struct Point { x: i32 }\n\
impl PartialEq for Point {\n\
  func eq(self: *Point, other: *Point) -> bool { (*self).x == (*other).x }\n\
}\n\
struct Pair { left: i32, right: i32 }\n\
func same(first: Pair, second: Pair) -> bool { first == second }\n";
    let (fixture, hir, results) = super::support::check_clean(source);
    let (_, body) = function(&fixture, &hir, "same");
    assert!(
        results.equality(body, tail(body)).is_none(),
        "a trait of another package is not the operator's trait"
    );
}
