//! Test-harness generation from `@test` attributes.

use std::process::Command;

use seal_codegen::HarnessKind;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile_harness};

#[test]
fn test_attributes_become_harness_entries() {
    let output = TempOutput::new("attribute-harness");
    compile_harness(
        "@test\nfunc first() {}\n@test\nfunc second() {}\ntest func legacy() {}",
        output.path(),
        OptLevel::O0,
        HarnessKind::Test,
    )
    .expect("the test harness compiles");

    let listed = Command::new(output.path())
        .arg("--list")
        .output()
        .expect("the harness runs");
    assert_eq!(listed.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["first", "second", "legacy"]
    );

    let first = Command::new(output.path())
        .args(["--run", "first"])
        .output()
        .expect("the harness runs");
    assert_eq!(first.status.code(), Some(0));

    let missing = Command::new(output.path())
        .args(["--run", "absent"])
        .output()
        .expect("the harness runs");
    assert_eq!(missing.status.code(), Some(2));
}

#[test]
fn bench_attributes_become_harness_entries() {
    let output = TempOutput::new("bench-attribute-harness");
    compile_harness(
        "@bench\nfunc measured() {}\nbench func legacy() {}",
        output.path(),
        OptLevel::O0,
        HarnessKind::Bench,
    )
    .expect("the benchmark harness compiles");

    let listed = Command::new(output.path())
        .arg("--list")
        .output()
        .expect("the harness runs");
    assert_eq!(listed.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["measured", "legacy"]
    );
}

#[test]
fn a_test_in_a_module_keeps_its_module_path_in_the_harness_name() {
    let output = TempOutput::new("attribute-harness-module");
    compile_harness(
        "module checks;\n@test\nfunc nested() {}\ntest func legacy_nested() {}",
        output.path(),
        OptLevel::O0,
        HarnessKind::Test,
    )
    .expect("the test harness compiles");

    let listed = Command::new(output.path())
        .arg("--list")
        .output()
        .expect("the harness runs");
    assert_eq!(listed.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["checks::nested", "checks::legacy_nested"]
    );
}

#[test]
fn a_harness_entry_ignores_the_process_entry_contract() {
    // A test target has its own generated entry. `main` returns a local type
    // with an `EntryReturn` implementation, but the harness never applies the
    // process contract: no conversion is selected, needed, or called.
    let source = "\
enum Outcome { Failure } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { 0 } \
} \
func main() -> Outcome { Outcome::Failure } \
@test \
func checks() { }";
    let output = TempOutput::new("harness-ignores-entry");
    compile_harness(source, output.path(), OptLevel::O0, HarnessKind::Test)
        .expect("the harness build ignores the process entry contract");
    let listed = Command::new(output.path())
        .arg("--list")
        .output()
        .expect("the harness runs");
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["checks"]
    );
    let run = Command::new(output.path())
        .args(["--run", "checks"])
        .output()
        .expect("the harness runs");
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn an_entry_return_implementation_does_not_relax_the_test_signature() {
    let source = "\
enum Outcome { Failure } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { 0 } \
} \
@test \
func invalid() -> Outcome { Outcome::Failure }";
    let output = TempOutput::new("harness-entry-signature");
    let error = compile_harness(source, output.path(), OptLevel::O0, HarnessKind::Test)
        .expect_err("a test function still must return `()`");
    assert_eq!(
        error.diag_code().map(|code| code.as_str()),
        Some("E8107"),
        "{error}"
    );
    assert!(error.to_string().contains("must return `()`"), "{error}");
}

#[test]
fn invalid_attribute_test_signatures_are_e8107() {
    for (suffix, source, detail) in [
        (
            "parameters",
            "@test\nfunc invalid(value: i32) {}",
            "takes parameters",
        ),
        (
            "generic",
            "@test\nfunc invalid<T>() {}",
            "declares generic parameters",
        ),
        (
            "return",
            "@test\nfunc invalid() -> i32 { 0 }",
            "must return `()`",
        ),
    ] {
        let output = TempOutput::new(&format!("attribute-harness-{suffix}"));
        let error = compile_harness(source, output.path(), OptLevel::O0, HarnessKind::Test)
            .expect_err("the invalid harness entry is rejected");
        assert_eq!(
            error.diag_code().map(|code| code.as_str()),
            Some("E8107"),
            "case: {suffix}"
        );
        assert!(error.to_string().contains(detail), "case {suffix}: {error}");
    }
}

#[test]
fn a_normal_executable_does_not_include_an_attribute_test() {
    let output = TempOutput::new("attribute-normal");
    support::compile(
        "@test\nfunc check() -> i32 { missing() }\nfunc main() -> i32 { 7 }",
        output.path(),
        seal_codegen::Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("the normal executable compiles");

    assert_eq!(support::run(output.path()).code(), Some(7));
}
