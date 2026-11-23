//! Borrow-checking matrix for the thin `raw_view` loan.

use super::support::{check_clean, check_errors};

#[test]
fn a_thin_raw_view_creates_a_pointee_loan() {
    let fixture = check_errors(
        "func f(pointer: *raw mut i32) -> i32 {\n\
           let first = unsafe { raw_view(pointer) };\n\
           let second = unsafe { raw_view(pointer) };\n\
           *first + *second\n\
         }",
    );
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn a_thin_exclusive_raw_view_conflicts_with_a_live_shared_view() {
    let fixture = check_errors(
        "func f() -> i32 {\n\
           let mut value = 1;\n\
           let shared = unsafe { raw_view(&value as *raw i32) };\n\
           let exclusive = unsafe { raw_view(&mut value as *raw mut i32) };\n\
           *shared + *exclusive\n\
         }",
    );
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn a_thin_raw_view_loan_conflicts_with_a_pointee_write() {
    let fixture = check_errors(
        "func f(pointer: *raw mut i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer) };\n\
           unsafe { *pointer = 1; }\n\
           *view\n\
         }",
    );
    fixture.expect("E5008", "exclusively borrowed");
}

#[test]
fn a_thin_raw_view_may_escape_the_frame() {
    check_clean(
        "func view(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }\n\
         func f(pointer: *raw i32) -> i32 { *view(pointer) + 1 }",
    );
}

#[test]
fn two_shared_thin_raw_views_coexist() {
    check_clean(
        "func f(pointer: *raw i32) -> i32 {\n\
           let first = unsafe { raw_view(pointer) };\n\
           let second = unsafe { raw_view(pointer) };\n\
           *first + *second\n\
         }",
    );
}
