//! Postfix propagation through the `Try` and `FromResidual` protocols.

use seal_hir::{ExprKind, Hir, HirExprId};
use seal_ty::TyId;

use crate::{TryExpression, TypeckResults};

use super::support;
use super::support::{Fixture, assert_invariants, check_clean, check_errors, ty_text_with};

/// Local carrier definitions used by the propagation tests.
///
/// The standard library does not yet install canonical `Try` implementations,
/// so each fixture declares the enums and protocol impls it exercises.
const STUBS: &str = "\
struct NoneError { value: i32 } \
enum Option<T> { Some(T), None } \
enum Result<T, E> { Ok(T), Err(E) } \
impl<T> Try<T, NoneError> for Option<T> { \
    func branch(self: Self) -> ControlFlow<NoneError, T> { \
        match self { \
            Option::Some(value) => ControlFlow::Continue(value), \
            Option::None => ControlFlow::Break(NoneError { value: 0 }), \
        } \
    } \
} \
impl<T> FromResidual<NoneError> for Option<T> { \
    func from_residual(residual: NoneError) -> Self { \
        let _ = residual; \
        Option::None \
    } \
} \
impl<T, E> Try<T, E> for Result<T, E> { \
    func branch(self: Self) -> ControlFlow<E, T> { \
        match self { \
            Result::Ok(value) => ControlFlow::Continue(value), \
            Result::Err(error) => ControlFlow::Break(error), \
        } \
    } \
} \
impl<T, E> FromResidual<E> for Result<T, E> { \
    func from_residual(error: E) -> Self { Result::Err(error) } \
} \
impl<T> Option<T> { \
    func ok_or<E>(self: Self, error: E) -> Result<T, E> { \
        match self { \
            Option::Some(value) => Result::Ok(value), \
            Option::None => Result::Err(error), \
        } \
    } \
} \
impl<T, E> Result<T, E> { \
    func ok(self: Self) -> Option<T> { \
        match self { \
            Result::Ok(value) => Option::Some(value), \
            Result::Err(error) => { let _ = error; Option::None } \
        } \
    } \
}";

fn with_stubs(body: &str) -> String {
    format!("{STUBS} {body}")
}

fn try_expression<'a>(hir: &Hir, results: &'a TypeckResults) -> (HirExprId, &'a TryExpression) {
    for (body, id, expression) in support::exprs(hir) {
        if matches!(expression.kind, ExprKind::Try { .. }) {
            let record = results
                .try_expression(body, id)
                .unwrap_or_else(|| panic!("the try expression {id:?} has no record"));
            return (id, record);
        }
    }
    panic!("the checked body contains no try expression");
}

fn check_cfg_clean(source: &str, test: bool, bench: bool) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let cfg = seal_hir::CfgEnvironment {
        test,
        bench,
        ..seal_hir::CfgEnvironment::default()
    };
    let (hir, results) = fixture.check_with_cfg(cfg, 64);
    fixture.assert_clean();
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

fn check_cfg_errors(source: &str, test: bool, bench: bool) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let cfg = seal_hir::CfgEnvironment {
        test,
        bench,
        ..seal_hir::CfgEnvironment::default()
    };
    let (hir, results) = fixture.check_with_cfg(cfg, 64);
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

fn expect_ty(fixture: &Fixture, hir: &Hir, ty: TyId, expected: &str) {
    assert_eq!(ty_text_with(fixture, hir, ty), expected);
}

#[test]
fn result_propagation_returns_the_output_and_records_both_calls() {
    let source = with_stubs(
        "func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
             let output = value?; \
             Result::Ok(output) \
         }",
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, expression) = try_expression(&hir, &results);

    expect_ty(&fixture, &hir, expression.carrier_ty, "Result<i32, i32>");
    expect_ty(&fixture, &hir, expression.output_ty, "i32");
    expect_ty(&fixture, &hir, expression.residual_ty, "i32");
    expect_ty(
        &fixture,
        &hir,
        expression.control_flow_ty,
        "ControlFlow<i32, i32>",
    );
    assert_eq!(expression.break_variant, 0);
    assert_eq!(expression.continue_variant, 1);
    assert_eq!(expression.break_field, 0);
    assert_eq!(expression.continue_field, 0);
    assert!(expression.branch.instance.is_some());
    assert!(expression.branch.symbolic.is_some());
    assert!(expression.from_residual.instance.is_some());
    assert!(expression.from_residual.symbolic.is_some());
}

#[test]
fn option_propagation_returns_the_output() {
    let source = with_stubs(
        "func convert(value: Option<i32>) -> Option<i32> { \
             let output = value?; \
             Option::Some(output) \
         }",
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, expression) = try_expression(&hir, &results);
    expect_ty(&fixture, &hir, expression.output_ty, "i32");
    expect_ty(&fixture, &hir, expression.residual_ty, "NoneError");
}

#[test]
fn a_custom_destination_converts_the_residual() {
    let source = with_stubs(
        "struct Carrier { code: i32 } \
         impl Try<i32, i32> for Carrier { \
             func branch(self: Self) -> ControlFlow<i32, i32> { \
                 ControlFlow::Continue(self.code) \
             } \
         } \
         impl FromResidual<i32> for Carrier { \
             func from_residual(code: i32) -> Self { Carrier { code: code } } \
         } \
         func convert(value: Result<i32, i32>) -> Carrier { \
             let output = value?; \
             Carrier { code: output } \
         }",
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, expression) = try_expression(&hir, &results);
    expect_ty(&fixture, &hir, expression.carrier_ty, "Result<i32, i32>");
    expect_ty(&fixture, &hir, expression.output_ty, "i32");
}

#[test]
fn generic_bounds_select_both_protocols_symbolically() {
    let source = with_stubs(
        "func produce<X>() -> X { produce() } \
         func convert<T: Try<i32, i32>, D: FromResidual<i32>>(value: T) -> D { \
             let output = value?; \
             let _ = output; \
             produce() \
         }",
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, expression) = try_expression(&hir, &results);
    assert!(expression.branch.instance.is_none());
    assert!(expression.from_residual.instance.is_none());
    assert!(expression.branch.symbolic.is_some());
    assert!(expression.from_residual.symbolic.is_some());
    expect_ty(&fixture, &hir, expression.output_ty, "i32");
}

#[test]
fn option_into_result_is_e3112_without_an_explicit_conversion() {
    let source = with_stubs(
        "func convert(value: Option<i32>) -> Result<i32, i32> { \
             let output = value?; \
             Result::Ok(output) \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3112", "cannot convert `NoneError` into");
    fixture.expect_help("E3112", "`FromResidual<NoneError>`");
}

#[test]
fn option_converts_into_result_after_ok_or() {
    let source = with_stubs(
        "func convert(value: Option<i32>) -> Result<i32, i32> { \
             let output = value.ok_or(0)?; \
             Result::Ok(output) \
         }",
    );
    check_clean(&source);
}

#[test]
fn result_converts_into_option_after_ok() {
    let source = with_stubs(
        "func convert(value: Result<i32, i32>) -> Option<i32> { \
             let output = value.ok()?; \
             Option::Some(output) \
         }",
    );
    check_clean(&source);
}

#[test]
fn result_into_option_is_e3112_without_an_explicit_conversion() {
    let source = with_stubs(
        "func convert(value: Result<i32, i32>) -> Option<i32> { \
             let output = value?; \
             Option::Some(output) \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3112", "cannot convert `i32` into");
}

#[test]
fn a_carrier_without_try_is_e3111() {
    let source = "struct Plain { value: i32 } \
                  func convert(value: Plain) -> Plain { let output = value?; output }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3111", "needs a `Try` implementation for `Plain`");
    fixture.expect_help("E3111", "implement `Try<Output, Residual>`");
}

#[test]
fn control_flow_is_not_a_propagation_carrier() {
    let source = "func convert(value: ControlFlow<i32, i32>) -> ControlFlow<i32, i32> { \
                  let output = value?; \
                  let _ = output; \
                  value \
              }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3111", "needs a `Try` implementation");
    fixture.expect("E3111", "ControlFlow");
}

#[test]
fn poll_is_not_a_propagation_carrier() {
    let source = "enum Poll<T> { Ready(T), Pending } \
                  func convert(value: Poll<i32>) -> Poll<i32> { \
                      let output = value?; \
                      let _ = output; \
                      Poll::Pending \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3111", "needs a `Try` implementation");
    fixture.expect("E3111", "Poll");
}

#[test]
fn a_dyn_try_is_never_a_carrier() {
    let source = "func convert(value: *dyn Try<i32, i32>) -> *dyn Try<i32, i32> { \
                      let output = value?; \
                      let _ = output; \
                      value \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E2065", "cannot be used as a trait object");
}

#[test]
fn a_destination_without_from_residual_is_e3112() {
    let source = with_stubs(
        "struct Plain { value: i32 } \
         func convert(value: Option<i32>) -> Plain { \
             let output = value?; \
             Plain { value: output } \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3112", "cannot convert `NoneError` into `Plain`");
}

#[test]
fn propagation_in_a_constant_is_e3113() {
    let source = with_stubs("const VALUE: i32 = { let carrier = Option::Some(1); carrier? };");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3113", "cannot be used in a constant context");
}

#[test]
fn propagation_in_a_static_is_e3113() {
    let source = with_stubs("static VALUE: Option<i32> = Option::Some(1)?;");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3113", "cannot be used in a constant context");
}

#[test]
fn propagation_in_a_const_function_is_e3113() {
    let source = with_stubs("const func value() -> Option<i32> { Option::Some(1)? }");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3113", "cannot be used in a constant context");
}

#[test]
fn an_unannotated_closure_is_e3114() {
    let source = with_stubs(
        "func make() { \
             let callback = || { Option::Some(1)? }; \
             let _ = callback; \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3114", "cannot infer the closure's return type for `?`");
}

#[test]
fn an_annotated_closure_propagates_into_its_own_result() {
    let source = with_stubs(
        "func make() { \
             let callback = || -> Option<i32> { Option::Some(Option::Some(1)?) }; \
             let _ = callback; \
         }",
    );
    check_clean(&source);
}

#[test]
fn an_expected_function_pointer_signature_fixes_the_closure_result() {
    let source = with_stubs(
        "func run(callback: func() -> Option<i32>) -> Option<i32> { callback() } \
         func make() -> Option<i32> { \
             run(|| { Option::Some(Option::Some(1)?) }) \
         }",
    );
    check_clean(&source);
}

#[test]
fn nested_closures_use_the_innermost_result() {
    let source = with_stubs(
        "func make() -> Option<i32> { \
             let outer = || -> Option<i32> { \
                 let inner = || -> Option<i32> { Option::Some(Option::Some(1)?) }; \
                 inner() \
             }; \
             outer() \
         }",
    );
    check_clean(&source);
}

#[test]
fn two_try_bounds_are_e3115() {
    let source = "func convert<T: Try<i32, i32> + Try<bool, bool>>(value: T) -> i32 { \
                      let output = value?; \
                      output \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3115", "more than one candidate applies");
    fixture.expect_help("E3115", "the `Try` candidates are");
}

#[test]
fn two_matching_from_residual_candidates_are_e3115() {
    let source = with_stubs(
        "struct Destination { value: i32 } \
         impl FromResidual<i32> for Destination { \
             func from_residual(code: i32) -> Self { Destination { value: code } } \
         } \
         impl<T> FromResidual<T> for Destination { \
             func from_residual(value: T) -> Self { \
                 let _ = value; \
                 Destination { value: 0 } \
             } \
         } \
         func convert(value: Result<i32, i32>) -> Destination { \
             let output = value?; \
             let _ = output; \
             Destination { value: 0 } \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3115", "more than one candidate applies");
    fixture.expect_help("E3115", "the `FromResidual` candidates are");
}

#[test]
fn an_unconstrained_protocol_output_is_e3116() {
    let source = "struct Carrier { value: i32 } \
                  impl<O, R> Try<O, R> for Carrier { \
                      func branch(self: Self) -> ControlFlow<R, O> { produce() } \
                  } \
                  func produce<T>() -> T { produce() } \
                  func convert(value: Carrier) -> Carrier { \
                      let output = value?; \
                      let _ = output; \
                      Carrier { value: 0 } \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3116", "cannot infer the result of `?`");
}

#[test]
fn propagation_in_main_requires_a_carrier_destination() {
    let source = with_stubs(
        "func main() -> i32 { \
             let output = Option::Some(1)?; \
             output \
         }",
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3112", "cannot convert `NoneError` into `i32`");
    fixture.expect_help("E3112", "make `main` return a carrier");
}

#[test]
fn propagation_in_main_into_a_carrier_is_accepted() {
    let source = with_stubs(
        "func main() -> Result<i32, NoneError> { \
             let output = Option::Some(1)?; \
             Result::Ok(output) \
         }",
    );
    check_clean(&source);
}

#[test]
fn propagation_in_a_test_function_is_e3112_with_the_helper_help() {
    let source = with_stubs(
        "test func propagation() { \
             let output = Option::Some(1)?; \
             let _ = output; \
         }",
    );
    let (fixture, _, _) = check_cfg_errors(&source, true, false);
    fixture.expect("E3112", "cannot be used in a `@test`");
    fixture.expect_help("E3112", "helper that returns the carrier");
}

#[test]
fn equality_assertions_are_allowed_in_a_bench_attribute() {
    check_cfg_clean(
        "@bench\nfunc check() { assert_eq(1, 1); assert_ne(1, 2); }",
        false,
        true,
    );
}

#[test]
fn equality_assertions_are_allowed_in_both_test_spellings() {
    for source in [
        "@test\nfunc check() { assert_eq(1, 1); assert_ne(1, 2); }",
        "test func check() { assert_eq(1, 1); assert_ne(1, 2); }",
    ] {
        check_cfg_clean(source, true, false);
    }
}

#[test]
fn propagation_in_an_attribute_test_is_e3112_with_the_helper_help() {
    let source = with_stubs(
        "@test\nfunc propagation() { \
             let output = Option::Some(1)?; \
             let _ = output; \
         }",
    );
    let (fixture, _, _) = check_cfg_errors(&source, true, false);
    fixture.expect("E3112", "cannot be used in a `@test`");
    fixture.expect_help("E3112", "helper that returns the carrier");
}

#[test]
fn propagation_in_a_benchmark_function_is_e3112_with_the_helper_help() {
    let source = with_stubs(
        "bench func propagation() { \
             let output = Option::Some(1)?; \
             let _ = output; \
         }",
    );
    let (fixture, _, _) = check_cfg_errors(&source, false, true);
    fixture.expect("E3112", "cannot be used in a `@bench`");
    fixture.expect_help("E3112", "benchmark");
}

#[test]
fn a_closure_inside_a_test_is_the_destination() {
    let source = with_stubs(
        "test func propagation() { \
             let callback = || -> Option<i32> { Option::Some(Option::Some(1)?) }; \
             let _ = callback; \
         }",
    );
    check_cfg_clean(&source, true, false);
}

#[test]
fn double_propagation_checks_each_carrier() {
    let source = with_stubs(
        "func convert(value: Option<Option<i32>>) -> Option<i32> { \
             let output = value??; \
             Option::Some(output) \
         }",
    );
    check_clean(&source);
}

#[test]
fn double_propagation_reports_e3111_when_the_inner_output_has_no_try() {
    let source = "struct Plain { value: i32 } \
                  struct Carrier { value: i32 } \
                  impl Try<Plain, i32> for Carrier { \
                      func branch(self: Self) -> ControlFlow<i32, Plain> { \
                          ControlFlow::Continue(Plain { value: self.value }) \
                      } \
                  } \
                  impl FromResidual<i32> for Carrier { \
                      func from_residual(code: i32) -> Self { Carrier { value: code } } \
                  } \
                  func convert(value: Carrier) -> Carrier { \
                      let output = value??; \
                      let _ = output; \
                      Carrier { value: 0 } \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3111", "needs a `Try` implementation for `Plain`");
}

#[test]
fn a_trait_default_body_propagates_through_the_self_bound() {
    let source = "trait Recover { \
                      func produce() -> Self; \
                      func recover(self: Self) -> Self \
                          where Self: Try<Self, i32> + FromResidual<i32> { \
                          Self::produce()? \
                      } \
                  }";
    check_clean(source);
}

#[test]
fn a_trait_default_body_without_the_conversion_bound_is_e3112() {
    let source = "trait Recover { \
                      func produce() -> Self; \
                      func recover(self: Self) -> Self \
                          where Self: Try<Self, i32> { \
                          Self::produce()? \
                      } \
                  }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3112", "cannot convert `i32` into");
}
