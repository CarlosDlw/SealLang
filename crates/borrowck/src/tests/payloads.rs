//! Loans carried by an aggregate payload.
//!
//! A reference stored inside an enum variant is reached through the variant
//! projection, so the loan record must use the same path. The tests below prove
//! that the loan travels with the payload: it keeps the borrowed local live,
//! and returning it cannot escape the frame.

use super::support::{check_clean, check_errors};

const VALUE: &str = "enum Wrapper { Value(*i32), Empty }\n";

#[test]
fn a_view_in_a_variant_payload_cannot_escape() {
    let source = format!(
        "{VALUE}\
         func wrap(value: *i32) -> Wrapper {{\n  Wrapper::Value(value)\n}}\n\
         func f(p: *i32) -> *i32 {{\n\
         \x20 let x = 1;\n\
         \x20 match wrap(&x) {{\n\
         \x20   Wrapper::Value(view) => view,\n\
         \x20   Wrapper::Empty => p,\n\
         \x20 }}\n\
         }}\n"
    );
    check_errors(&source).expect("E5004", "local");
}

#[test]
fn a_view_in_a_named_variant_payload_cannot_escape() {
    let source = "\
        enum Wrapper { Value { view: *i32 }, Empty }\n\
        func wrap(value: *i32) -> Wrapper {\n  Wrapper::Value { view: value }\n}\n\
        func f(p: *i32) -> *i32 {\n\
          let x = 1;\n\
          match wrap(&x) {\n\
            Wrapper::Value { view } => view,\n\
            Wrapper::Empty => p,\n\
          }\n\
        }\n";
    check_errors(source).expect("E5004", "local");
}

#[test]
fn a_view_through_a_variant_payload_round_trip_is_allowed() {
    let source = "\
        enum Wrapper { Value(*i32), Empty }\n\
        func wrap(value: *i32) -> Wrapper {\n  Wrapper::Value(value)\n}\n\
        func unwrap(wrapper: Wrapper, fallback: *i32) -> *i32 {\n\
          match wrapper {\n\
            Wrapper::Value(view) => view,\n\
            Wrapper::Empty => fallback,\n\
          }\n\
        }\n\
        func f(p: *i32) -> *i32 {\n  unwrap(wrap(p), p)\n}\n";
    check_clean(source);
}

#[test]
fn a_view_in_a_variant_payload_keeps_the_local_borrowed() {
    let source = format!(
        "{VALUE}\
         func wrap(value: *i32) -> Wrapper {{\n  Wrapper::Value(value)\n}}\n\
         func f() -> i32 {{\n\
         \x20 let mut x = 1;\n\
         \x20 let held = wrap(&x);\n\
         \x20 x = 2;\n\
         \x20 match held {{\n\
         \x20   Wrapper::Value(view) => *view,\n\
         \x20   Wrapper::Empty => 0,\n\
         \x20 }}\n\
         }}\n"
    );
    check_errors(&source).expect("E5001", "borrowed");
}

#[test]
fn a_view_in_a_variant_payload_read_before_the_write_is_allowed() {
    let source = format!(
        "{VALUE}\
         func wrap(value: *i32) -> Wrapper {{\n  Wrapper::Value(value)\n}}\n\
         func f() -> i32 {{\n\
         \x20 let mut x = 1;\n\
         \x20 let held = wrap(&x);\n\
         \x20 let seen = match held {{\n\
         \x20   Wrapper::Value(view) => *view,\n\
         \x20   Wrapper::Empty => 0,\n\
         \x20 }};\n\
         \x20 x = 2;\n\
         \x20 seen\n\
         }}\n"
    );
    check_clean(&source);
}

#[test]
fn a_view_bound_by_if_let_cannot_escape() {
    let source = "\
        enum Option { None, Some(*i32) }\n\
        func f(fallback: *i32) -> *i32 {\n\
          let x = 1;\n\
          let held = Option::Some(&x);\n\
          if let Option::Some(view) = held {\n\
            view\n\
          } else {\n\
            fallback\n\
          }\n\
        }\n";
    check_errors(source).expect("E5004", "local");
}

#[test]
fn a_view_in_a_nested_variant_payload_cannot_escape() {
    let source = "\
        struct Held { view: *i32 }\n\
        enum Outer { One(Held), None }\n\
        func wrap(value: *i32) -> Outer {\n  Outer::One(Held { view: value })\n}\n\
        func f(p: *i32) -> *i32 {\n\
          let x = 1;\n\
          match wrap(&x) {\n\
            Outer::One(held) => held.view,\n\
            Outer::None => p,\n          }\n\
        }\n";
    check_errors(source).expect("E5004", "local");
}

#[test]
fn a_copy_of_a_variant_payload_keeps_the_loan() {
    let source = format!(
        "{VALUE}\
         func copy_of(wrapper: Wrapper) -> Wrapper {{\n  wrapper\n}}\n\
         func f() -> i32 {{\n\
         \x20 let mut x = 1;\n\
         \x20 let held = Wrapper::Value(&x);\n\
         \x20 let again = copy_of(held);\n\
         \x20 x = 2;\n\
         \x20 match again {{\n\
         \x20   Wrapper::Value(view) => *view,\n\
         \x20   Wrapper::Empty => 0,\n\
         \x20 }}\n\
         }}\n"
    );
    check_errors(&source).expect("E5001", "borrowed");
}
