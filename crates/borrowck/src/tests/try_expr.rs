//! Move checking across postfix propagation.

use super::support::{check_clean, check_errors};

/// Protocol definitions used by the propagation fixtures.
const STUBS: &str = "\
enum Result<T, E> { Ok(T), Err(E) } \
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
}";

fn with_stubs(body: &str) -> String {
    format!("{STUBS} {body}")
}

#[test]
fn a_shared_borrow_live_across_successful_propagation_is_allowed() {
    check_clean(&with_stubs(
        "struct Holder { value: i32 } \
         func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
             let holder = Holder { value: 7 }; \
             let shared = &holder.value; \
             let output = value?; \
             Result::Ok(output + *shared) \
         }",
    ));
}

#[test]
fn propagation_inside_a_loop_uses_a_fresh_carrier_each_iteration() {
    check_clean(&with_stubs(
        "func make(value: i32) -> Result<i32, i32> { Result::Ok(value) } \
         func convert() -> Result<i32, i32> { \
             let mut index = 0; \
             while index < 3 { \
                 let output = make(index)?; \
                 let _ = output; \
                 index = index + 1; \
             } \
             Result::Ok(index) \
         }",
    ));
}

#[test]
fn moving_a_borrowed_carrier_is_rejected() {
    let fixture = check_errors(&with_stubs(
        "func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
             let shared = &value; \
             let output = value?; \
             let keep = shared; \
             let _ = keep; \
             Result::Ok(output) \
         }",
    ));
    fixture.expect("E5002", "borrowed");
}

#[test]
fn a_carrier_moved_by_propagation_cannot_be_used_again() {
    let fixture = check_errors(&with_stubs(
        "func consume(value: Result<i32, i32>) { } \
         func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
             let output = value?; \
             consume(value); \
             Result::Ok(output) \
         }",
    ));
    fixture.expect("E5005", "was moved");
}

#[test]
fn propagation_does_not_carry_a_loan_the_callee_never_returns() {
    // The error type carries a reference, so its region is elided where the type
    // is declared. The callee returns no reference, so the carrier holds no loan
    // and leaving the frame with it is not an escape.
    check_clean(&with_stubs(
        "enum Failure { Name(*str) } \
         struct Bag { raw: i32 } \
         func plain_free(bag: *Bag) -> Result<(), Failure> { \
             let _ = bag; Result::Ok(()) } \
         func build() -> Result<(), Failure> { \
             let bag = Bag { raw: 1 }; \
             let _ = plain_free(&bag)?; \
             Result::Ok(()) \
         }",
    ));
}

#[test]
fn a_view_carried_by_propagation_cannot_escape() {
    let fixture = check_errors(&with_stubs(
        "func read(value: i32) -> Result<*i32, i32> { \
             let x = 1; \
             let held: Result<*i32, i32> = match value { \
                 0 => Result::Ok(&x), \
                 _ => Result::Err(1), \
             }; \
             let view = held?; \
             Result::Ok(view) \
         }",
    ));
    fixture.expect("E5004", "local");
}

#[test]
fn a_carrier_moved_again_by_propagation_is_rejected() {
    let fixture = check_errors(&with_stubs(
        "struct Pair { left: Result<i32, i32>, right: i32 } \
         func forward(value: Result<i32, i32>) -> Result<i32, i32> { value } \
         func convert(pair: Pair) -> Result<i32, i32> { \
             let moved = forward(pair.left); \
             let value = pair.left?; \
             let _ = moved; \
             Result::Ok(value) \
         }",
    ));
    fixture.expect("E5005", "was moved");
}
