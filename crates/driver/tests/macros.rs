//! End-to-end macro expansion through the driver.
//!
//! The HIR suites check the lowered shape of an expansion. This file checks the
//! same program through the real pipeline: parse, expand, resolve, type-check,
//! and code generation all have to accept it before the driver reports success.

mod support;

use support::{SourceFile, reject};

#[test]
fn a_program_with_macros_in_every_value_position_compiles() {
    let program = r#"macro doubled -> expr { ($value:expr) => $value + $value }

macro int -> ty { () => i32 }

macro any -> pat { () => _ }

macro two_values -> stmt { () => { let left = 3; let right = 4; } }

macro array -> expr { ($($element:expr),*) => [$($element),*] }

func main() -> i32 {
  let value = 5;
  two_values!();
  let total = doubled!(value);
  let values: [int!(); 3] = array!(1, 2, 3);
  let last = match values[2] {
    any!() => 0,
  };
  total + last
}
"#;

    let output = SourceFile::new("macro-expansion", program).check();
    assert!(
        output.status.success(),
        "the driver rejected a valid macro program:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_stdlib_macro_example_compiles() {
    // The example is user-facing documentation, so it is compiled here to keep
    // it from rotting into something the compiler no longer accepts.
    let example = include_str!("../../../examples/stdlib/tests/macros.sl");
    let output = SourceFile::new("macro-example", example).check();
    assert!(
        output.status.success(),
        "the macro example does not compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_call_in_the_wrong_position_reports_e2221() {
    reject(
        "macro-wrong-position",
        r#"macro text -> expr { () => 0 }

func main() -> i32 {
  let value: text!() = 0;
  value
}
"#,
        "E2221",
        "cannot be used as a type",
    );
}

#[test]
fn a_program_with_item_macros_compiles() {
    let program = r#"macro make_counter -> item {
  () => {
    struct #Counter { value: i32 }
    impl Counter { func zero() -> Counter { Counter { value: 0 } } }
    func #helper() -> i32 { 3 }
  }
}

make_counter!();

func main() -> i32 {
  let counter = Counter::zero();
  counter.value + helper()
}
"#;

    let output = SourceFile::new("item-macro-expansion", program).check();
    assert!(
        output.status.success(),
        "the driver rejected a valid item macro program:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_unknown_macro_reports_e2220() {
    reject(
        "macro-unknown",
        r#"func main() -> i32 {
  missing!()
}
"#,
        "E2220",
        "unknown macro `missing`",
    );
}
