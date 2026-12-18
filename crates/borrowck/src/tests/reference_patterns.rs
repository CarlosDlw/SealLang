//! Borrow checking of reference and binding modifiers.

use super::support::{check_clean, check_errors};

#[test]
fn a_shared_reference_binding_keeps_the_scrutinee_borrowed() {
    let fixture = check_errors(
        "func f() -> i32 { \
           let mut value = 1; \
           let binding = match value { ref x => x }; \
           value = 2; \
           *binding \
         }",
    );
    fixture.expect("E5001", "borrowed");
}

#[test]
fn a_ref_mut_binding_blocks_exclusive_use_of_the_scrutinee() {
    let fixture = check_errors(
        "func f() -> i32 { \
           let mut value = 1; \
           let binding = match value { ref mut x => x }; \
           value = 2; \
           *binding \
         }",
    );
    fixture.expect("E5008", "exclusively borrowed");
}

#[test]
fn a_reference_binding_of_a_temporary_scrutinee_cannot_escape() {
    let fixture = check_errors("func f() -> *i32 { match 1 { ref x => x } }");
    fixture.expect("E5004", "local");
}

#[test]
fn a_reference_binding_of_an_exclusive_temporary_cannot_escape() {
    let fixture = check_errors("func f() -> *mut i32 { match 1 { ref mut x => x } }");
    fixture.expect("E5004", "local");
}

#[test]
fn a_ref_mut_binding_may_mutate_the_matched_place() {
    check_clean(
        "func f() -> i32 { \
           let mut value = 1; \
           match value { \
             ref mut x => { *x = 2; *x }, \
           } \
         }",
    );
}

#[test]
fn a_guard_may_read_an_exclusive_reference_binding_pointer() {
    check_clean(
        "func f(pointer: *mut i32) -> i32 { \
           match *pointer { \
             ref mut binding if { let alias = binding; true } => { \
               *binding = 7; \
               *binding \
             }, \
             _ => 0, \
           } \
         }",
    );
    check_clean(
        "func f(pointer: *mut i32) -> i32 { \
           match pointer { \
             &mut ref mut binding if { let alias = binding; true } => { \
               *binding = 7; \
               *binding \
             }, \
             _ => 0, \
           } \
         }",
    );
}

#[test]
fn an_explicit_reference_pattern_binding_can_outlive_the_match() {
    check_clean(
        "func f(value: *i32) -> i32 { \
           let binding = match value { &x => x }; \
           binding \
         }",
    );
}
