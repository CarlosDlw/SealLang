//! The macro authoring prelude at the declaration boundary.
//!
//! Each case compiles a real program against the shipped standard library. The
//! zero-import cases are the contract that motivated the slice: a macro
//! declaration must not need a `use` for the authoring surface. The ordinary
//! body case is the negative half of the same rule.

mod support;

use std::process::Command;

use support::{SourceFile, reject};

/// Builds `source` and returns the exit status of the program it produces.
fn runs(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary).output().unwrap_or_else(|error| {
        panic!(
            "{name}: the built program does not run: {error}; build stderr:\n{}",
            String::from_utf8_lossy(&build.stderr)
        )
    });
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

#[test]
fn a_bang_macro_needs_no_imports() {
    let source = r#"
@supermacro
func answer(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::Ok(Expansion::of(quote_text("42")))
}

func main() -> i32 {
  answer!() as i32
}
"#;
    assert_eq!(runs("prelude-zero-imports", source), 42);
}

#[test]
fn a_fully_qualified_declaration_is_accepted() {
    let source = r#"
@supermacro
func answer(
  input: std::supermacro::Invocation,
) -> std::supermacro::Outcome<std::supermacro::Expr> {
  let _ = input;
  std::supermacro::Outcome::Ok(std::supermacro::Expansion::of(
    std::supermacro::quote::quote_text("42"),
  ))
}

func main() -> i32 {
  answer!() as i32
}
"#;
    assert_eq!(runs("prelude-qualified", source), 42);
}

#[test]
fn an_ordinary_body_does_not_see_the_macro_prelude() {
    let source = r#"
func main() -> i32 {
  let _ = Expansion::of(quote_text("42"));
  0
}
"#;
    let output = reject(
        "prelude-ordinary-leak",
        source,
        "E2002",
        "cannot find type `Expansion` in this scope",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("prelude-zero-imports"),
        "the negative case borrowed the acceptance source"
    );
}
