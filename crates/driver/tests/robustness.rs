//! Hostile and malformed macro input reaches a diagnostic, never a panic.

use std::path::Path;
use std::process::{Command, Output};

mod support;

use support::SourceFile;

fn sealc() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
}

fn output(file: &SourceFile) -> Output {
    file.check()
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn assert_no_panic(output: &Output, source: &str) {
    let text = text(output);
    assert!(
        !text.contains("panicked") && !text.contains("internal compiler error"),
        "the driver must not panic on:\n{source}\noutput: {text}"
    );
}

#[test]
fn a_malformed_rule_never_panics_the_driver() {
    let sources = [
        "macro broken -> expr { ($value:expr) => }\n\nfunc main() -> i32 { broken!(1) }\n",
        "macro broken -> expr { ( => 1 }\n\nfunc main() -> i32 { broken!(1) }\n",
        "macro broken -> expr { ($value:) => 1 }\n\nfunc main() -> i32 { broken!(1) }\n",
        "macro broken -> expr {\n\nfunc main() -> i32 { 0 }\n",
    ];
    for source in sources {
        let file = SourceFile::new("malformed-rule", source);
        let result = output(&file);
        assert_no_panic(&result, source);
        assert!(!result.status.success(), "the source is rejected: {source}");
    }
}

#[test]
#[test]
fn a_malformed_region_never_panics_the_driver() {
    let sources = [
        "func f(value: *' i32) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f(value: *'a) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f<'a(value: i32) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f<'a,>(value: *'a i32) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f<'a, 'a>(value: *'a i32) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f(cb: for<'a func(i32)) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f(cb: for<> func()) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "func f(cb: for<'a,> func(*'a i32)) -> i32 { 0 }\n\nfunc main() -> i32 { 0 }\n",
        "trait T<> {}\n\nfunc main() -> i32 { 0 }\n",
        "impl<'a, T> Deref<'a> for T {}\n\nfunc main() -> i32 { 0 }\n",
    ];
    for source in sources {
        let file = SourceFile::new("malformed-region", source);
        let result = output(&file);
        assert_no_panic(&result, source);
    }
}

#[test]
fn a_truncated_template_never_panics() {
    let sources = [
        "macro broken -> item { () => { func `x`( } }\n\nbroken!();\n",
        "macro broken -> expr { () => ( 1 + }\n\nfunc main() -> i32 { broken!() }\n",
        "macro broken -> stmt { () => { let x = } }\n\nfunc main() -> i32 { broken!(); 0 }\n",
    ];
    for source in sources {
        let file = SourceFile::new("truncated-template", source);
        let result = output(&file);
        assert_no_panic(&result, source);
    }
}

#[test]
fn an_empty_argv_still_reports_a_usage_error() {
    let result = sealc().output().expect("the compiler runs");
    assert!(!result.status.success(), "an empty command line fails");
    assert_no_panic(&result, "<empty argv>");
    let text = String::from_utf8_lossy(&result.stderr);
    assert!(
        text.contains("Usage"),
        "the failure is a usage message: {text}"
    );
}

#[test]
fn the_expander_has_no_io_calls() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/expand/src");
    let mut checked = 0;
    for entry in walk(&root) {
        let text = std::fs::read_to_string(&entry).expect("the source is readable");
        for needle in [
            "println!",
            "eprintln!",
            "std::fs",
            "std::process",
            "std::env",
            "std::io",
        ] {
            assert!(
                !text.contains(needle),
                "{} must stay pure and contains `{needle}`",
                entry.display()
            );
        }
        checked += 1;
    }
    assert!(checked > 5, "the audit saw the whole crate");
}

fn walk(directory: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).expect("the directory is readable") {
        let entry = entry.expect("entry");
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "tests") {
                continue;
            }
            files.extend(walk(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}
