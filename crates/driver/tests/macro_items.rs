//! Item-position macro calls through the real driver.
//!
//! The HIR suites check the lowered shape of an expansion. This file runs the
//! same shapes through the pipeline a user sees: parse, expand, resolve,
//! type-check, and code generation all have to accept the program, or the
//! driver has to report the documented code.

mod support;

use support::{SourceFile, reject};

fn accept(name: &str, program: &str) {
    let output = SourceFile::new(name, program).check();
    assert!(
        output.status.success(),
        "the driver rejected a valid item-macro program:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_item_macro_program_runs() {
    // `check` runs the whole front end plus code generation, which is what a
    // program has to survive before it can be executed.
    let program = r#"macro make -> item {
  () => {
    func #answer() -> i32 { 42 }
  }
}

make!();

func main() -> i32 {
  answer()
}
"#;

    accept("item-macro-program", program);
}

#[test]
fn an_item_macro_generates_a_getter() {
    let program = r#"macro getter -> item {
  ($field:ident) => {
    impl Point {
      func `get_$field`(self: *Point) -> i32 { (*self).x }
    }
  }
}

struct Point { x: i32 }

getter!(x);

func main() -> i32 {
  let point = Point { x: 1 };
  point.get_x()
}
"#;

    accept("item-macro-getter", program);
}

#[test]
fn an_item_macro_generates_a_macro() {
    let program = r#"macro make -> item {
  ($name:ident) => {
    internal macro $name -> expr { () => 9 }
  }
}

make!(value);

func main() -> i32 {
  value!()
}
"#;

    accept("item-macro-macro", program);
}

#[test]
fn an_item_macro_generates_a_test() {
    let program = r#"macro make -> item {
  () => {
    @test func generated_check() -> i32 { 0 }
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    accept("item-macro-test", program);
}

#[test]
fn an_item_macro_generates_a_cfg_item() {
    let program = r#"macro make -> item {
  () => {
    @cfg(feature("extra")) func #extra() -> i32 { 1 }
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    accept("item-macro-cfg", program);
}

#[test]
fn a_generated_module_is_e2243() {
    let program = r#"macro make -> item {
  () => {
    module inner;
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    reject("item-macro-module", program, "E2243", "module");
}

#[test]
fn a_generated_import_is_hygienic() {
    let program = r#"func source() -> i32 { 4 }

macro make -> item {
  () => {
    use root::source as imported;
    func #run() -> i32 { imported() }
  }
}

make!();

func main() -> i32 {
  run()
}
"#;

    accept("item-macro-import", program);

    let leaky = r#"func source() -> i32 { 4 }

macro make -> item {
  () => {
    use root::source as imported;
    func #run() -> i32 { imported() }
  }
}

make!();

func main() -> i32 {
  imported()
}
"#;

    reject("item-macro-import-leak", leaky, "E2002", "`imported`");
}
