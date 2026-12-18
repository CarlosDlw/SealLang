//! Differential and panic coverage for the extended numeric methods.

use super::support::{Arg, Fixture, int, panic_message};

struct Case {
    ty: &'static str,
    expression: &'static str,
}

const CASES: &[Case] = &[
    Case {
        ty: "u8",
        expression: "10u8.abs_diff(200u8)",
    },
    Case {
        ty: "u8",
        expression: "250u8.midpoint(255u8)",
    },
    Case {
        ty: "i8",
        expression: "(-128i8).midpoint(127i8)",
    },
    Case {
        ty: "u8",
        expression: "2u8.pow(8u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).pow(7u32)",
    },
    Case {
        ty: "u8",
        expression: "200u8.isqrt()",
    },
    Case {
        ty: "i8",
        expression: "127i8.isqrt()",
    },
    Case {
        ty: "i8",
        expression: "(-7i8).div_euclid(4i8)",
    },
    Case {
        ty: "i8",
        expression: "(-7i8).rem_euclid(4i8)",
    },
    Case {
        ty: "i8",
        expression: "7i8.div_ceil(4i8)",
    },
    Case {
        ty: "u8",
        expression: "7u8.div_ceil(4u8)",
    },
    Case {
        ty: "u8",
        expression: "17u8.next_multiple_of(8u8)",
    },
    Case {
        ty: "i8",
        expression: "(-17i8).next_multiple_of(8i8)",
    },
    Case {
        ty: "bool",
        expression: "0u8.is_multiple_of(0u8)",
    },
    Case {
        ty: "bool",
        expression: "8u8.is_multiple_of(0u8)",
    },
    Case {
        ty: "bool",
        expression: "16u8.is_multiple_of(4u8)",
    },
    Case {
        ty: "u8",
        expression: "129u8.next_power_of_two()",
    },
    Case {
        ty: "u8",
        expression: "128u8.next_power_of_two()",
    },
    Case {
        ty: "bool",
        expression: "128u8.is_power_of_two()",
    },
    Case {
        ty: "bool",
        expression: "0u8.is_power_of_two()",
    },
    Case {
        ty: "u32",
        expression: "3u8.count_zeros()",
    },
    Case {
        ty: "u32",
        expression: "128u8.leading_ones()",
    },
    Case {
        ty: "u32",
        expression: "7u8.trailing_ones()",
    },
    Case {
        ty: "u32",
        expression: "200u8.bit_width()",
    },
    Case {
        ty: "u32",
        expression: "0u8.bit_width()",
    },
    Case {
        ty: "u8",
        expression: "200u8.isolate_highest_one()",
    },
    Case {
        ty: "u8",
        expression: "0u8.isolate_highest_one()",
    },
    Case {
        ty: "u8",
        expression: "200u8.isolate_lowest_one()",
    },
    Case {
        ty: "u8",
        expression: "0x12u8.reverse_bits()",
    },
    Case {
        ty: "u8",
        expression: "1u8.unbounded_shl(8u32)",
    },
    Case {
        ty: "u8",
        expression: "1u8.unbounded_shl(3u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).unbounded_shr(8u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).unbounded_shr(1u32)",
    },
    Case {
        ty: "u8",
        expression: "200u8.wrapping_add_signed(-10i8)",
    },
    Case {
        ty: "u8",
        expression: "5u8.wrapping_sub_signed(-10i8)",
    },
    Case {
        ty: "u8",
        expression: "250u8.saturating_add_signed(10i8)",
    },
    Case {
        ty: "u8",
        expression: "5u8.saturating_add_signed(-10i8)",
    },
    Case {
        ty: "u8",
        expression: "5u8.saturating_sub_signed(10i8)",
    },
    Case {
        ty: "u8",
        expression: "5u8.saturating_sub_signed(-10i8)",
    },
    Case {
        ty: "i8",
        expression: "(-128i8).saturating_div(-1i8)",
    },
    Case {
        ty: "u8",
        expression: "4u8.saturating_pow(4u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).saturating_pow(7u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).saturating_pow(8u32)",
    },
    Case {
        ty: "u8",
        expression: "10u8.wrapping_div(3u8)",
    },
    Case {
        ty: "i8",
        expression: "(-128i8).wrapping_div(-1i8)",
    },
    Case {
        ty: "i8",
        expression: "(-128i8).wrapping_rem(-1i8)",
    },
    Case {
        ty: "u8",
        expression: "200u8.wrapping_neg()",
    },
    Case {
        ty: "i8",
        expression: "(-128i8).wrapping_neg()",
    },
    Case {
        ty: "u8",
        expression: "200u8.wrapping_shl(10u32)",
    },
    Case {
        ty: "i8",
        expression: "(-2i8).wrapping_shr(1u32)",
    },
    Case {
        ty: "u8",
        expression: "4u8.wrapping_pow(4u32)",
    },
    Case {
        ty: "u8",
        expression: "250u8.strict_add(5u8)",
    },
    Case {
        ty: "u8",
        expression: "250u8.strict_sub(5u8)",
    },
    Case {
        ty: "u8",
        expression: "20u8.strict_mul(5u8)",
    },
    Case {
        ty: "u8",
        expression: "10u8.strict_div(3u8)",
    },
    Case {
        ty: "u8",
        expression: "10u8.strict_rem(3u8)",
    },
    Case {
        ty: "i8",
        expression: "(-7i8).strict_div_euclid(4i8)",
    },
    Case {
        ty: "i8",
        expression: "(-7i8).strict_rem_euclid(4i8)",
    },
    Case {
        ty: "u8",
        expression: "0u8.strict_neg()",
    },
    Case {
        ty: "u8",
        expression: "3u8.strict_shl(2u32)",
    },
    Case {
        ty: "u8",
        expression: "12u8.strict_shr(2u32)",
    },
    Case {
        ty: "u8",
        expression: "2u8.strict_pow(7u32)",
    },
    Case {
        ty: "u8",
        expression: "1u8.strict_add_signed(2i8)",
    },
    Case {
        ty: "u8",
        expression: "3u8.strict_sub_signed(2i8)",
    },
    Case {
        ty: "u8",
        expression: "unsafe { 10u8.unchecked_add(20u8) }",
    },
    Case {
        ty: "u8",
        expression: "unsafe { 20u8.unchecked_sub(10u8) }",
    },
    Case {
        ty: "u8",
        expression: "unsafe { 10u8.unchecked_mul(20u8) }",
    },
    Case {
        ty: "u8",
        expression: "unsafe { 3u8.unchecked_shl(2u32) }",
    },
    Case {
        ty: "u8",
        expression: "unsafe { 12u8.unchecked_shr(2u32) }",
    },
    Case {
        ty: "u32",
        expression: "1000u32.ilog10()",
    },
    Case {
        ty: "u32",
        expression: "8u8.ilog2()",
    },
    Case {
        ty: "u32",
        expression: "100u32.ilog(10u32)",
    },
    Case {
        ty: "u32",
        expression: "100i32.ilog(10i32)",
    },
    Case {
        ty: "u16",
        expression: "0x1234u16.to_be()",
    },
    Case {
        ty: "u16",
        expression: "0x1234u16.to_le()",
    },
    Case {
        ty: "u16",
        expression: "0x1234u16.from_be()",
    },
    Case {
        ty: "u16",
        expression: "0x1234u16.from_le()",
    },
    Case {
        ty: "[u8; 2]",
        expression: "0x1234u16.to_le_bytes()",
    },
    Case {
        ty: "[u8; 2]",
        expression: "0x1234u16.to_ne_bytes()",
    },
    Case {
        ty: "u16",
        expression: "0u16.from_le_bytes([0x34u8, 0x12u8])",
    },
    Case {
        ty: "u16",
        expression: "0u16.from_ne_bytes([0x34u8, 0x12u8])",
    },
    Case {
        ty: "(u8, bool)",
        expression: "250u8.carrying_add(10u8, true)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "3u8.borrowing_sub(5u8, false)",
    },
    Case {
        ty: "(u8, u8)",
        expression: "200u8.carrying_mul(20u8, 3u8)",
    },
    Case {
        ty: "(u8, u8)",
        expression: "200u8.carrying_mul_add(20u8, 3u8, 4u8)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "250u8.overflowing_add(10u8)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "250u8.overflowing_add_signed(10i8)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "5u8.overflowing_sub_signed(10i8)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "20u8.overflowing_mul(20u8)",
    },
    Case {
        ty: "(i8, bool)",
        expression: "(-128i8).overflowing_div(-1i8)",
    },
    Case {
        ty: "(i8, bool)",
        expression: "(-128i8).overflowing_div_euclid(-1i8)",
    },
    Case {
        ty: "(i8, bool)",
        expression: "(-128i8).overflowing_rem(-1i8)",
    },
    Case {
        ty: "(i8, bool)",
        expression: "(-128i8).overflowing_rem_euclid(-1i8)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "200u8.overflowing_neg()",
    },
    Case {
        ty: "(u8, bool)",
        expression: "0u8.overflowing_neg()",
    },
    Case {
        ty: "(u8, bool)",
        expression: "200u8.overflowing_shl(10u32)",
    },
    Case {
        ty: "(i8, bool)",
        expression: "(-2i8).overflowing_shr(9u32)",
    },
    Case {
        ty: "(u8, bool)",
        expression: "3u8.overflowing_pow(5u32)",
    },
    Case {
        ty: "bool",
        expression: "65u8.is_ascii()",
    },
    Case {
        ty: "bool",
        expression: "128u8.is_ascii()",
    },
    Case {
        ty: "bool",
        expression: "65u8.is_ascii_alphabetic()",
    },
    Case {
        ty: "bool",
        expression: "65u8.is_ascii_lowercase()",
    },
    Case {
        ty: "bool",
        expression: "97u8.is_ascii_lowercase()",
    },
    Case {
        ty: "bool",
        expression: "90u8.is_ascii_alphanumeric()",
    },
    Case {
        ty: "bool",
        expression: "57u8.is_ascii_digit()",
    },
    Case {
        ty: "bool",
        expression: "102u8.is_ascii_hexdigit()",
    },
    Case {
        ty: "bool",
        expression: "33u8.is_ascii_punctuation()",
    },
    Case {
        ty: "bool",
        expression: "126u8.is_ascii_graphic()",
    },
    Case {
        ty: "bool",
        expression: "10u8.is_ascii_whitespace()",
    },
    Case {
        ty: "bool",
        expression: "127u8.is_ascii_control()",
    },
    Case {
        ty: "u8",
        expression: "97u8.to_ascii_uppercase()",
    },
    Case {
        ty: "u8",
        expression: "65u8.to_ascii_lowercase()",
    },
    Case {
        ty: "bool",
        expression: "65u8.eq_ignore_ascii_case(97u8)",
    },
    Case {
        ty: "bool",
        expression: "64u8.eq_ignore_ascii_case(65u8)",
    },
];

#[test]
fn extended_integer_methods_agree_between_vm_and_const_evaluation() {
    for case in CASES {
        let source = format!(
            "const EXPR: {} = {};\nfunc run() -> {} {{ {} }}",
            case.ty, case.expression, case.ty, case.expression
        );
        let fixture = Fixture::clean(&source);
        let evaluated =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fixture.const_value("EXPR")))
                .unwrap_or_else(|_| panic!("constant evaluation failed for `{}`", case.expression));
        let executed = fixture
            .call("run", &[])
            .unwrap_or_else(|error| panic!("`{}` failed: {error}", case.expression));
        assert_eq!(
            executed, evaluated,
            "`{}` disagrees between the VM and constant evaluation",
            case.expression
        );
    }
}

#[test]
fn mutating_ascii_methods_update_the_value() {
    let fixture = Fixture::clean(
        "func upper() -> u8 { let mut value = 97u8; value.make_ascii_uppercase(); value }\n\
         func lower() -> u8 { let mut value = 65u8; value.make_ascii_lowercase(); value }\n\
         func unchanged() -> u8 { let mut value = 0xC3u8; value.make_ascii_lowercase(); value }",
    );
    assert_eq!(int(&fixture.call("upper", &[]).expect("upper")), 65);
    assert_eq!(int(&fixture.call("lower", &[]).expect("lower")), 97);
    assert_eq!(
        int(&fixture.call("unchanged", &[]).expect("unchanged")),
        0xC3
    );
}

fn expect_panic(source: &str, message: &str) {
    let fixture = Fixture::clean(source);
    let error = fixture.expect_code("run", &[], "E2320");
    assert_eq!(panic_message(&error), message, "source: {source}");
}

#[test]
fn numeric_method_panics_match_the_shared_contract() {
    expect_panic(
        "func run() -> u8 { 1u8.wrapping_div(0u8) }",
        seal_methods::INT_DIVISION_BY_ZERO,
    );
    expect_panic(
        "func run() -> u8 { 250u8.strict_add(10u8) }",
        seal_methods::INT_OVERFLOW,
    );
    expect_panic(
        "func run() -> u8 { 3u8.strict_shl(8u32) }",
        seal_methods::INT_INVALID_SHIFT,
    );
    expect_panic(
        "func run() -> u8 { unsafe { 250u8.unchecked_add(10u8) } }",
        seal_methods::INT_UNCHECKED_PRECONDITION,
    );
    expect_panic(
        "func run() -> u8 { unsafe { 3u8.unchecked_shl(8u32) } }",
        seal_methods::INT_UNCHECKED_PRECONDITION,
    );
    expect_panic(
        "func run() -> u32 { 0u8.ilog2() }",
        seal_methods::INT_NON_POSITIVE_LOG,
    );
    expect_panic(
        "func run() -> u32 { 8u8.ilog(1u8) }",
        seal_methods::INT_INVALID_LOG_BASE,
    );
    expect_panic(
        "func run() -> i8 { (-1i8).isqrt() }",
        seal_methods::INT_NEGATIVE_SQRT,
    );
}

#[test]
fn numeric_methods_validate_scalar_arguments() {
    let fixture = Fixture::clean("func run(value: u8) -> u8 { value.wrapping_add_signed(-1i8) }");
    assert_eq!(
        int(&fixture.call("run", &[Arg::Int(0)]).expect("wrapped")),
        255
    );
}
