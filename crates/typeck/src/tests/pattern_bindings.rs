//! Type checking of binding modifiers and guard interactions.

use super::support::{
    check_clean, check_errors, first_binding, function, match_arms, ty_text_with,
};

#[test]
fn a_mut_binding_local_allows_reassignment() {
    let (_, _, _) =
        check_clean("func f(value: i32) -> i32 { match value { mut x => { x = x + 1; x } } }");

    let (fixture, _, _) =
        check_errors("func f(value: i32) -> i32 { match value { x => { x = 1; x } } }");
    fixture.expect("E3004", "not declared as mutable");
}

#[test]
fn a_ref_binding_borrows_copy_and_non_copy_values_shared() {
    let (fixture, hir, results) =
        check_clean("func f(value: i32) -> i32 { match value { ref x => *x } }");
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*i32"
    );

    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         func f(token: Token) -> i32 { match token { ref whole => (*whole).value } }",
    );
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );
}

#[test]
fn a_ref_mut_binding_requires_exclusive_access_at_every_layer() {
    let (fixture, hir, results) = check_clean(
        "func f() -> i32 { let mut value = 1; match value { ref mut x => { *x = 2; *x } } }",
    );
    let (_, body) = function(&fixture, &hir, "f");
    let mut found = None;
    for arm in match_arms(body) {
        if let Some(binding) = first_binding(body, arm.pattern) {
            found = Some(binding);
        }
    }
    let binding = found.expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*mut i32"
    );

    check_clean("func f() -> i32 { match 7 { ref mut x => { *x = 9; *x } } }");

    let (fixture, _, _) =
        check_errors("func f(value: i32) -> i32 { match value { ref mut x => { *x = 2; *x } } }");
    fixture.expect("E2127", "cannot borrow");
    fixture.expect_help("E2127", "declare the place with `let mut`");

    let (fixture, _, _) = check_errors(
        "struct Point { x: i32 } \
         func f(point: *Point) -> i32 { match point { Point { ref mut x } => *x } }",
    );
    fixture.expect("E2127", "matches through a shared reference");

    let (fixture, _, _) = check_errors(
        "struct Point { x: i32 } \
         func f(point: **Point) -> i32 { match point { Point { ref mut x } => *x } }",
    );
    fixture.expect("E2127", "matches through a shared reference");

    let (fixture, _, _) =
        check_errors("func f(pointer: *i32) -> i32 { match *pointer { ref mut x => *x } }");
    fixture.expect("E2127", "cannot borrow");

    check_clean(
        "func f(pointer: *mut i32) -> i32 { match *pointer { ref mut x => { *x = 2; *x } } }",
    );
    check_clean(
        "struct Point { x: i32 } \
         func f(point: *mut Point) -> i32 { \
           match point { Point { ref mut x } => { *x = 5; *x } } \
         }",
    );
}

#[test]
fn a_guard_may_read_reference_bindings_without_mutating_the_source() {
    let (_, _, _) =
        check_clean("func f(value: i32) -> i32 { match value { ref x if *x > 0 => *x, _ => 0 } }");
    let (_, _, _) = check_clean(
        "func f(value: *mut i32) -> i32 { \
           match *value { ref mut x if *x > 0 => *x, _ => 0 } \
         }",
    );
    let (_, _, _) = check_clean(
        "func f(pointer: *mut i32) -> i32 { \
           match *pointer { \
             ref mut x if { let alias = x; true } => *x, \
             _ => 0, \
           } \
         }",
    );
    let (_, _, _) = check_clean(
        "func f(pointer: *mut i32) -> i32 { \
           match *pointer { ref mut x if (|| *x > 0)() => *x, _ => 0 } \
         }",
    );
}

#[test]
fn a_guard_cannot_write_or_borrow_reference_bindings_exclusively() {
    let (fixture, _, _) = check_errors(
        "func f(pointer: *mut i32) -> i32 { \
           match *pointer { ref mut x if { *x = 1; true } => *x, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot write");
    fixture.expect_help("E2045", "move the mutation into the arm body");

    let (fixture, _, _) = check_errors(
        "func takes(pointer: *mut i32) -> bool { (*pointer) > 0 } \
         func f(pointer: *mut i32) -> i32 { \
           match *pointer { ref mut x if takes(&mut *x) => *x, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot borrow");
    fixture.expect_help("E2045", "move the mutation into the arm body");

    let (fixture, _, _) = check_errors(
        "func f(value: i32) -> i32 { \
           match value { ref x if { *x = 1; true } => *x, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot write");
}
