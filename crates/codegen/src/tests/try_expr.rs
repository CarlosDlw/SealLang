//! Code generation for postfix propagation.
//!
//! The end-to-end tests execute the fixture. This test records the IR shape the
//! audit relies on: two direct protocol calls, a discriminant switch, and a
//! return in the same body.

use crate::tests::support::{front_end, function_ir, lowered_module_ir};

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

const BODY: &str = "\
func convert(value: Result<i32, i32>) -> Result<i32, i32> { \
    let output = value?; \
    Result::Ok(output) \
}";

#[test]
fn propagation_lowers_to_direct_calls_a_switch_and_a_return() {
    let source = format!("{STUBS} {BODY}");
    let compiled = front_end(&source);
    let ir = lowered_module_ir(&compiled);
    let body = function_ir(&ir, "seal.convert");

    assert!(
        body.contains("call") && body.contains("seal.Result.branch"),
        "the branch call is missing:\n{body}"
    );
    assert!(
        body.contains("call") && body.contains("seal.Result.from_residual"),
        "the residual conversion call is missing:\n{body}"
    );
    assert!(
        body.contains("switch i32"),
        "the discriminant switch is missing:\n{body}"
    );
    assert!(
        body.contains("ret "),
        "the early-return path is missing:\n{body}"
    );
}
