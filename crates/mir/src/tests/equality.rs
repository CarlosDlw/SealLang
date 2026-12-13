//! Equality operators through `PartialEq`.
//!
//! The lowering has two shapes: a call with two shared borrows when the type has
//! an implementation, and the structural comparison otherwise.

use seal_ty::RefKind;

use super::support::{assignments, function, lower_clean_in_core};
use crate::rvalue::Rvalue;

/// The standard-library declaration the operator looks up.
const CORE_CMP: &str = "\
public trait PartialEq {\n\
  func eq(self: *Self, other: *Self) -> bool;\n\
  func ne(self: *Self, other: *Self) -> bool { !self.eq(other) }\n\
}\n\
public trait Eq: PartialEq {}\n";

/// Counts the rvalues of one kind in a body.
struct Counts {
    calls: usize,
    shared_borrows: usize,
    binaries: usize,
    negations: usize,
}

fn counts(body: &crate::body::Body) -> Counts {
    let mut counts = Counts {
        calls: 0,
        shared_borrows: 0,
        binaries: 0,
        negations: 0,
    };
    for (_, rvalue) in assignments(body) {
        match rvalue {
            Rvalue::Call { .. } => counts.calls += 1,
            Rvalue::Ref { kind, .. } if *kind == RefKind::Shared => counts.shared_borrows += 1,
            Rvalue::Binary { .. } => counts.binaries += 1,
            Rvalue::Unary { .. } => counts.negations += 1,
            _ => {}
        }
    }
    counts
}

#[test]
fn an_implementation_lowers_to_a_call_with_two_borrows() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
         }}\n\
         impl Eq for Point {{}}\n\
         func same(left: Point, right: Point) -> bool {{ left == right }}\n"
    );
    let (fixture, hir, mir) = lower_clean_in_core(&source);
    let body = function(&fixture, &hir, &mir, "same");
    let counts = counts(body);
    assert_eq!(counts.calls, 1, "the operator is one call");
    assert_eq!(counts.shared_borrows, 2, "both operands are borrowed");
    assert_eq!(counts.binaries, 0, "no structural comparison is left");
    assert_eq!(counts.negations, 0);
}

#[test]
fn an_inherited_ne_lowers_to_eq_and_a_negation() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Point {{ x: i32 }}\n\
         impl PartialEq for Point {{\n\
           func eq(self: *Point, other: *Point) -> bool {{ (*self).x == (*other).x }}\n\
         }}\n\
         impl Eq for Point {{}}\n\
         func different(left: Point, right: Point) -> bool {{ left != right }}\n"
    );
    let (fixture, hir, mir) = lower_clean_in_core(&source);
    let body = function(&fixture, &hir, &mir, "different");
    let counts = counts(body);
    assert_eq!(counts.calls, 1, "`eq` is called");
    assert_eq!(counts.shared_borrows, 2);
    assert_eq!(counts.negations, 1, "the answer is negated");
}

#[test]
fn a_type_without_an_implementation_lowers_to_one_comparison() {
    let source = format!(
        "{CORE_CMP}\n\
         struct Pair {{ left: i32, right: i32 }}\n\
         func same(first: Pair, second: Pair) -> bool {{ first == second }}\n"
    );
    let (fixture, hir, mir) = lower_clean_in_core(&source);
    let body = function(&fixture, &hir, &mir, "same");
    let counts = counts(body);
    assert_eq!(counts.calls, 0, "no call is made");
    assert_eq!(counts.binaries, 1, "one structural comparison");
    assert_eq!(counts.shared_borrows, 0);
}
