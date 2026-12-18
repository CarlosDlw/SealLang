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

    let (fixture, _, _) =
        check_errors("const func f() { let mut raw = 65u8; raw.make_ascii_lowercase(); }");
    fixture.expect("E4022", "not available in a constant context");
}

#[test]
fn extended_descriptors_type_their_results_and_arguments() {
    let source = "\
        func probe() -> bool { \
            let abs: u8 = (-1i8).abs_diff(1i8); \
            let carry: (u8, bool) = 250u8.carrying_add(10u8, true); \
            let borrow: (u8, bool) = 3u8.borrowing_sub(5u8, false); \
            let product: (u8, u8) = 200u8.carrying_mul(20u8, 3u8); \
            let product_add: (u8, u8) = 200u8.carrying_mul_add(20u8, 3u8, 4u8); \
            let wide: (u128, u128) = 2u128.carrying_mul(3u128, 4u128); \
            let signed: u8 = 250u8.wrapping_add_signed(-10i8); \
            let sat: u8 = 250u8.saturating_add_signed(10i8); \
            let ovf: (u8, bool) = 200u8.overflowing_shl(10u32); \
            let strict: i8 = (-128i8).saturating_div(-1i8); \
            let bytes: [u8; 2] = 0x1234u16.to_le_bytes(); \
            let rebuilt: u16 = 0u16.from_le_bytes([0x34u8, 0x12u8]); \
            let ascii: bool = 65u8.eq_ignore_ascii_case(97u8); \
            let lower: u8 = 65u8.to_ascii_lowercase(); \
            let log: u32 = 1000u32.ilog10(); \
            let root: u8 = 200u8.isqrt(); \
            let mut mutable = 65u8; \
            mutable.make_ascii_lowercase(); \
            abs == 2u8 && carry.1 && borrow.1 && product.1 == 15u8 \
                && product_add.1 == 15u8 && wide.1 == 0u128 && signed == 240u8 \
                && sat == 255u8 && ovf.1 && strict == 127i8 \
                && bytes[0] == 0x34u8 && rebuilt == 0x1234u16 && ascii \
                && lower == 97u8 && log == 3u32 && root == 14u8 \
                && mutable == 97u8 \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "probe");
    let last = tail(body);
    expect_ty(&hir, expr_ty(&results, body, last), "bool");
}

#[test]
fn signed_rhs_parameters_require_the_signed_same_width_type() {
    let (fixture, _, _) = check_errors("func f() -> u8 { 1u8.wrapping_add_signed(1u8) }");
    fixture.expect("E3001", "mismatched types");

    let source = "const func f() -> u8 { unsafe { 1u8.unchecked_add(2u8) } }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "f");
    let last = tail(body);
    expect_ty(&hir, expr_ty(&results, body, last), "u8");

    let (fixture, _, _) = check_errors("func f() -> u8 { 1u8.unchecked_add(2u8) }");
    fixture.expect("E3070", "requires an `unsafe` block");
}

#[test]
fn ascii_domain_applies_only_to_u8() {
    let (fixture, _, _) = check_errors("func f(value: i8) -> bool { value.is_ascii() }");
    fixture.expect("E3027", "no method named `is_ascii`");

    let (fixture, _, _) = check_errors("func f(value: u16) -> u8 { value.to_ascii_uppercase() }");
    fixture.expect("E3027", "no method named `to_ascii_uppercase`");

    let (fixture, _, _) =
        check_errors("func f(value: u16) -> bool { value.eq_ignore_ascii_case(1u16) }");
    fixture.expect("E3027", "no method named `eq_ignore_ascii_case`");
}
