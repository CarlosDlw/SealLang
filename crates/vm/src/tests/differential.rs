//! Differential tests: the VM and constant evaluation agree on scalars.
//!
//! Both engines run the same MIR, so one expression evaluated twice must produce
//! one value. A divergence means the interpreter and the evaluator disagree about
//! the language, which is the failure this test exists to catch.

use super::support::{Arg, Fixture, int};

/// One expression to evaluate both ways.
struct Case {
    /// The type the expression produces.
    ty: &'static str,
    /// The expression, identical in the `const` item and the function body.
    expression: &'static str,
}

const CASES: &[Case] = &[
    Case {
        ty: "i32",
        expression: "1 + 2 * 3 - 4 / 2",
    },
    Case {
        ty: "i32",
        expression: "(1 << 5) | 3",
    },
    Case {
        ty: "i32",
        expression: "7 % 3 - 9",
    },
    Case {
        ty: "u8",
        expression: "250 + 10",
    },
    Case {
        ty: "i8",
        expression: "100 * 3",
    },
    Case {
        ty: "f64",
        expression: "1.5 * 2.0 - 0.25",
    },
    Case {
        ty: "bool",
        expression: "3 < 4 && !(2 == 2)",
    },
    Case {
        ty: "char",
        expression: "'z'",
    },
];

#[test]
fn scalar_expressions_agree_with_constant_evaluation() {
    for case in CASES {
        let source = format!(
            "const EXPR: {} = {};\nfunc run() -> {} {{ {} }}",
            case.ty, case.expression, case.ty, case.expression
        );
        let fixture = Fixture::clean(&source);
        let evaluated = fixture.const_value("EXPR");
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
fn division_by_zero_agrees_with_constant_evaluation() {
    let fixture = Fixture::compile("const EXPR: i32 = 1 / 0;\nfunc run() -> i32 { 1 / 0 }");
    let error = fixture.expect_code("run", &[], "E2320");
    assert_eq!(
        super::support::panic_message(&error),
        "attempt to divide by zero"
    );
}

#[test]
fn a_constant_item_read_agrees_with_constant_evaluation() {
    let fixture = Fixture::clean("const EXPR: i32 = 6 * 7;\nfunc run() -> i32 { EXPR }");
    let evaluated = fixture.const_value("EXPR");
    let executed = fixture.call("run", &[]).expect("the constant is read");
    assert_eq!(executed, evaluated);
}

#[test]
fn arguments_agree_with_constant_evaluation() {
    let fixture = Fixture::clean(
        "const EXPR: i32 = 6 * 7;\n\
         func mul(a: i32, b: i32) -> i32 { a * b }",
    );
    let executed = fixture
        .call("mul", &[Arg::Int(6), Arg::Int(7)])
        .expect("multiplied");
    assert_eq!(int(&executed), int(&fixture.const_value("EXPR")));
}
