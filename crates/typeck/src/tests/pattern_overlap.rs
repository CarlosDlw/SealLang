//! Type checking of overlapping `@` bindings.

use super::support::{Fixture, check_clean};

#[test]
fn an_at_binding_cannot_overlap_a_by_value_move() {
    let fixture = Fixture::new(
        "struct Inner { n: i32 } \
         struct Outer { inner: Inner } \
         func read(outer: Outer) -> i32 { \
           match outer { whole @ Outer { inner } => whole.inner.n + inner.n } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2124", "overlaps");
    fixture.expect_help("E2124", "by reference");
}

#[test]
fn an_at_binding_may_overlap_a_copy_subpattern() {
    let (_, _, _) = check_clean(
        "struct Inner { n: i32 } \
         struct Outer { inner: Inner } \
         func read(outer: Outer) -> i32 { \
           match outer { whole @ Outer { inner: Inner { n } } => whole.inner.n + n } \
         }",
    );
}

#[test]
fn an_at_binding_through_a_reference_borrows_both_bindings() {
    let (_, _, _) = check_clean(
        "struct Inner { n: i32 } \
         struct Outer { inner: Inner } \
         func read(outer: *Outer) -> i32 { \
           match outer { whole @ Outer { inner } => (*whole).inner.n + (*inner).n } \
         }",
    );
}

#[test]
fn an_at_binding_over_an_or_pattern_of_copy_values_is_clean() {
    let (_, _, _) = check_clean(
        "func classify(value: i32) -> i32 { \
           match value { n @ (1 | 2) => n, _ => 0 } \
         }",
    );
}
