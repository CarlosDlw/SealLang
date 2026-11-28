//! Cost and stack behavior of expansion through the real compiler binary.

use std::path::Path;
use std::process::Command;

mod support;

use support::SourceFile;

fn text(output: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn check(source: &str, name: &str) -> (std::process::Output, String) {
    let file = SourceFile::new(name, source);
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(["check", "--no-stdlib"])
        .arg(file.path())
        .env("RUST_MIN_STACK", "8388608")
        .output()
        .expect("the compiler runs");
    let text = text(&output);
    (output, text)
}

#[test]
fn the_round_limit_is_reported_without_a_stack_overflow() {
    let mut source = String::new();
    for round in 0..70 {
        source.push_str(&format!(
            "macro m{round} -> item {{ () => {{ m{}!(); }} }}\n",
            round + 1
        ));
    }
    source.push_str(
        "macro m70 -> item { () => { internal func `deep`() -> i32 { 1 } } }\n\nm0!();\n",
    );
    let (output, text) = check(&source, "round-limit");
    assert!(
        !text.contains("panicked") && !text.contains("stack overflow"),
        "the round limit is a diagnostic, not a crash: {text}"
    );
    assert!(!output.status.success(), "the chain exceeds the limit");
    assert!(
        text.contains("E2226"),
        "the item-round budget is reported: {text}"
    );
}

#[test]
fn a_deep_but_legal_expansion_succeeds_with_the_documented_stack() {
    let mut matcher = String::from("$value:tt");
    for _ in 0..15 {
        matcher = format!("$( {matcher} )*");
    }
    let source =
        format!("macro deep -> expr {{ ({matcher}) => 1 }}\n\nfunc main() -> i32 {{ deep!(a) }}\n");
    let (output, text) = check(&source, "deep-legal");
    assert!(
        output.status.success(),
        "nesting below the limit succeeds: {text}"
    );
    assert!(!text.contains("panicked"), "{text}");
}

#[test]
fn rust_min_stack_is_documented_for_the_deep_nesting_fixture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let macros = std::fs::read_to_string(root.join("docs/language/macros.md"))
        .expect("the macro guide is readable");
    assert!(
        macros.contains("RUST_MIN_STACK=8388608"),
        "the guide names the stack the deep fixtures need"
    );
    let conformance = std::fs::read_to_string(root.join("docs/spec/conformance.md"))
        .expect("the conformance gate is readable");
    assert!(conformance.contains("RUST_MIN_STACK=8388608"));
}
