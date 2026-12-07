//! Expansion failures that are not budget refusals.
//!
//! A cross-query cycle is `E2360`, not the cancellation `E2326`: the cycle is a
//! property of the question graph and must keep its own explanation now that
//! cancellation shares the expansion error path.

use crate::tests::support::{capture_session, lower_one};

/// A helper that invokes the macro currently compiling it.
const CROSS_QUERY_CYCLE: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

public func helper() -> Outcome<Expr> {
  recur!(1)
}

@supermacro
func recur(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  helper()
}

func main() -> i32 {
  recur!(1) as i32
}
";

#[test]
fn the_existing_cross_query_cycle_is_still_e2360() {
    let (session, capture) = capture_session();
    let _ = lower_one(&session, CROSS_QUERY_CYCLE, 1);
    let diagnostics = capture.diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code().map(|code| code.as_str()) == Some("E2360") }),
        "the cross-query cycle keeps its code: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| { diagnostic.code().map(|code| code.as_str()) != Some("E2326") }),
        "a cycle is not reported as cancellation: {diagnostics:?}"
    );
}
