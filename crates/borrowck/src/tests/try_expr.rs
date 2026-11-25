//! Move checking across postfix propagation.

use super::support::check_errors;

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
fn a_carrier_moved_again_by_propagation_is_rejected() {
    let fixture = check_errors(&with_stubs(
        "struct Pair { left: Result<i32, i32>, right: i32 } \
         func convert(pair: Pair) -> Result<i32, i32> { \
             let moved = pair.left; \
             let value = pair.left?; \
             let _ = moved; \
             Result::Ok(value) \
         }",
    ));
    fixture.expect("E5005", "was moved");
}
