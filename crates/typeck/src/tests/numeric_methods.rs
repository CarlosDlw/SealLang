//! Numeric method descriptors, domains, and aggregate result types.

use super::support::{check_clean, check_errors, expect_ty, expr_ty, function, tail};

#[test]
fn aggregate_and_converted_results_have_their_descriptor_types() {
    let source = "\
        func probe() -> bool { \
            let pair = 255u8.overflowing_add(1u8); \
            let x: u8 = pair.0; \
            let flag: bool = pair.1; \
            let bytes = 258u16.to_be_bytes(); \
            let signed: i8 = 200u8.cast_signed(); \
            let widened: u16 = 200u8.widening_mul(200u8); \
            let rebuilt: u16 = 0u16.from_be_bytes([1u8, 2u8]); \
            let upper: bool = 65u8.is_ascii_uppercase(); \
            let ch: char = unsafe { 65u8.as_ascii_unchecked() }; \
            let mut raw = 97u8; \
            raw.make_ascii_uppercase(); \
            flag && x == 0u8 && bytes[0] == 1u8 && signed == -56i8 \
                && widened == 40000u16 && rebuilt == 258u16 \
                && upper && ch == 'A' && raw == 65u8 \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "probe");
    let last = tail(body);
    expect_ty(&hir, expr_ty(&results, body, last), "bool");
}

#[test]
fn domains_hide_methods_on_disallowed_widths() {
    let (fixture, _, _) = check_errors("func f(value: u16) -> bool { value.is_ascii_uppercase() }");
    fixture.expect("E3027", "no method named `is_ascii_uppercase`");

    let (fixture, _, _) = check_errors("func f(value: u128) -> u128 { value.widening_mul(value) }");
    fixture.expect("E3027", "no method named `widening_mul`");

    let (fixture, _, _) =
        check_errors("func f(value: usize) -> usize { value.widening_mul(value) }");
    fixture.expect("E3027", "no method named `widening_mul`");
}

#[test]
fn byte_array_and_mutability_contracts_are_diagnosed() {
    let (fixture, _, _) = check_errors("func f() -> u16 { 0u16.from_be_bytes([1u8, 2u8, 3u8]) }");
    fixture.expect("E3001", "mismatched types");

    let (fixture, _, _) = check_errors("func f() { let raw = 97u8; raw.make_ascii_uppercase(); }");
    fixture.expect("E3029", "not a mutable place");

    let (fixture, _, _) = check_errors("func f() -> char { 65u8.as_ascii_unchecked() }");
    fixture.expect("E3070", "requires an `unsafe` block");
}

#[test]
fn mutating_ascii_methods_are_rejected_in_constant_contexts() {
    let (fixture, _, _) =
        check_errors("const func f() { let mut raw = 97u8; raw.make_ascii_uppercase(); }");
    fixture.expect("E4022", "not available in a constant context");
}
