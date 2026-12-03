//! Scalars: arithmetic, shifts, comparisons, and casts.

use super::support::{Arg, Fixture, boolean, float, int, panic_message};

#[test]
fn integer_addition_wraps_like_codegen() {
    let fixture = Fixture::clean("func add(a: i8, b: i8) -> i8 { a + b }");
    let value = fixture
        .call("add", &[Arg::Int(127), Arg::Int(1)])
        .expect("wrapping");
    assert_eq!(int(&value), 128, "127 + 1 wraps to the i8 minimum");
}

#[test]
fn integer_subtraction_wraps() {
    let fixture = Fixture::clean("func sub(a: u8, b: u8) -> u8 { a - b }");
    let value = fixture
        .call("sub", &[Arg::Int(0), Arg::Int(1)])
        .expect("wrapping");
    assert_eq!(int(&value), 255);
}

#[test]
fn integer_multiplication_wraps() {
    let fixture = Fixture::clean("func mul(a: i8, b: i8) -> i8 { a * b }");
    let value = fixture
        .call("mul", &[Arg::Int(100), Arg::Int(3)])
        .expect("wrapping");
    assert_eq!(int(&value), 300 & 0xff);
}

#[test]
fn division_truncates_toward_zero() {
    let fixture = Fixture::clean("func div(a: i32, b: i32) -> i32 { a / b }");
    let negative = u128::from(u32::MAX - 6); // `-7` as an `i32`
    let value = fixture
        .call("div", &[Arg::Int(negative), Arg::Int(2)])
        .expect("truncating");
    assert_eq!(int(&value), u128::from(u32::MAX - 2), "-7 / 2 is -3");
}

#[test]
fn division_by_zero_is_a_panic() {
    let fixture = Fixture::clean("func div(a: i32, b: i32) -> i32 { a / b }");
    let error = fixture.expect_code("div", &[Arg::Int(1), Arg::Int(0)], "E2320");
    assert_eq!(
        panic_message(&error),
        "attempt to divide by zero",
        "the message matches codegen's"
    );
}

#[test]
fn remainder_by_zero_is_a_panic() {
    let fixture = Fixture::clean("func rem(a: i32, b: i32) -> i32 { a % b }");
    let error = fixture.expect_code("rem", &[Arg::Int(1), Arg::Int(0)], "E2320");
    assert_eq!(
        panic_message(&error),
        "attempt to calculate the remainder with a divisor of zero"
    );
}

#[test]
fn signed_division_overflow_is_a_panic() {
    let fixture = Fixture::clean("func div(a: i8, b: i8) -> i8 { a / b }");
    let error = fixture.expect_code("div", &[Arg::Int(128), Arg::Int(255)], "E2320");
    assert_eq!(panic_message(&error), "attempt to divide with overflow");
}

#[test]
fn shifts_mask_the_amount() {
    let fixture = Fixture::clean("func shift(value: u8, amount: u8) -> u8 { value << amount }");
    let value = fixture
        .call("shift", &[Arg::Int(1), Arg::Int(8)])
        .expect("masked");
    assert_eq!(int(&value), 1, "the shift amount is taken modulo the width");
}

#[test]
fn arithmetic_shift_keeps_the_sign() {
    let fixture = Fixture::clean("func shift(value: i8) -> i8 { value >> 1 }");
    let value = fixture
        .call("shift", &[Arg::Int(248)])
        .expect("sign preserving");
    assert_eq!(int(&value), 252, "-8 >> 1 is -4");
}

#[test]
fn bitwise_operators_stay_inside_the_width() {
    let fixture = Fixture::clean("func mix(value: u8) -> u8 { (value & 15) | 240 }");
    let value = fixture.call("mix", &[Arg::Int(255)]).expect("mixed");
    assert_eq!(int(&value), 255);
    let value = fixture.call("mix", &[Arg::Int(16)]).expect("masked");
    assert_eq!(int(&value), 240);
}

#[test]
fn comparisons_follow_signedness() {
    let fixture = Fixture::clean(
        "func less(a: i8, b: i8) -> bool { a < b } \
         func below(a: u8, b: u8) -> bool { a < b }",
    );
    assert!(boolean(
        &fixture
            .call("less", &[Arg::Int(255), Arg::Int(0)])
            .expect("-1 < 0")
    ));
    assert!(!boolean(
        &fixture
            .call("below", &[Arg::Int(255), Arg::Int(0)])
            .expect("255 < 0 is false")
    ));
}

#[test]
fn a_cast_truncates_when_it_narrows() {
    let fixture = Fixture::clean("func narrow(v: i32) -> u8 { v as u8 }");
    let value = fixture.call("narrow", &[Arg::Int(300)]).expect("narrowed");
    assert_eq!(int(&value), 44);
}

#[test]
fn a_cast_sign_extends_when_it_widens() {
    let fixture = Fixture::clean("func widen(v: i8) -> i32 { v as i32 }");
    let value = fixture.call("widen", &[Arg::Int(255)]).expect("widened");
    assert_eq!(int(&value), u128::from(u32::MAX), "-1 widened to i32");
}

#[test]
fn float_arithmetic_follows_ieee() {
    let fixture = Fixture::clean("func half(v: f64) -> f64 { v / 2.0 }");
    let value = fixture.call("half", &[Arg::Float(5.0)]).expect("halved");
    assert_eq!(float(&value), 2.5);
}

#[test]
fn a_float_comparison_with_nan_is_false() {
    let fixture = Fixture::clean("func less(a: f64, b: f64) -> bool { a < b }");
    assert!(!boolean(
        &fixture
            .call("less", &[Arg::Float(f64::NAN), Arg::Float(1.0)])
            .expect("NaN is unordered")
    ));
}

#[test]
fn characters_compare_by_scalar_value() {
    let fixture = Fixture::clean("func after(a: char, b: char) -> bool { a > b }");
    assert!(boolean(
        &fixture
            .call("after", &[Arg::Char('b'), Arg::Char('a')])
            .expect("ordered")
    ));
}

#[test]
fn the_unit_value_compares_equal_to_itself() {
    let fixture = Fixture::clean("func same() -> bool { let x = (); let y = (); x == y }");
    assert!(boolean(
        &fixture.call("same", &[]).expect("unit equals unit")
    ));
}
