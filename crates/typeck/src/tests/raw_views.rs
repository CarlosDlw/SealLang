//! The `raw_view` builtin: thin source typing and the unsafe boundary.

use super::support::{check_clean, check_errors, expect_ty, expr_ty, function, tail};

#[test]
fn a_thin_raw_view_returns_a_checked_reference() {
    let (fixture, hir, results) = check_clean(
        "func shared(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }\n\
         func exclusive(pointer: *raw mut i32) -> *mut i32 { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [("shared", "*i32"), ("exclusive", "*mut i32")] {
        let (_, body) = function(&fixture, &hir, name);
        expect_ty(&hir, expr_ty(&results, tail(&hir, body)), expected);
    }
}

#[test]
fn a_raw_view_requires_unsafe() {
    let (fixture, _, _) = check_errors("func f(pointer: *raw i32) -> *i32 { raw_view(pointer) }");
    fixture.expect("E3070", "requires an `unsafe` block");
}

#[test]
fn a_raw_view_source_must_be_a_raw_pointer() {
    let (fixture, _, _) =
        check_errors("func f(value: *i32) -> *i32 { unsafe { raw_view(value) } }");
    fixture.expect("E3109", "requires a raw pointer");
}

#[test]
fn unsupported_pointees_are_rejected_in_the_thin_slice() {
    for source in [
        "func f(pointer: *raw str) -> *str { unsafe { raw_view(pointer) } }",
        "func f(pointer: *raw [i32]) -> *[i32] { unsafe { raw_view(pointer) } }",
        "trait Shape { func area(self: *Self) -> i32; }\n\
         func f(pointer: *raw dyn Shape) -> *dyn Shape { unsafe { raw_view(pointer) } }",
        "extern type Opaque;\n\
         func f(pointer: *raw Opaque) -> *Opaque { unsafe { raw_view(pointer) } }",
    ] {
        let (fixture, _, _) = check_errors(source);
        fixture.expect("E3109", "unsupported pointee type");
    }
}
