//! End-to-end coverage for Option-returning wrappers, radix parsing, and the
//! constant-evaluation paths they depend on.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "seal-driver-numeric-checked-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("fixture root");
    Fixture { root }
}

fn write(root: &Path, name: &str, contents: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, contents).expect("fixture source");
    path
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(arguments)
        .output()
        .expect("sealc runs")
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn assert_runs_with_42(path: &Path, label: &str) {
    for level in ["0", "2"] {
        let output = run(&["run", path.to_str().expect("path is UTF-8"), "-O", level]);
        assert_eq!(
            output.status.code(),
            Some(42),
            "{label} -O{level}: stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{label} -O{level}: unexpected stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn checked_methods_and_radix_parsing_run_at_both_optimization_levels() {
    assert_runs_with_42(&fixture_path("checked_methods.sl"), "checked methods");
    assert_runs_with_42(&fixture_path("from_str_radix.sl"), "radix parsing");
}

#[test]
fn option_wrappers_and_parsing_are_available_core_only() {
    let checked = fixture_path("checked_methods.sl");
    let parsed = fixture_path("from_str_radix.sl");
    for (path, label) in [(&checked, "checked methods"), (&parsed, "radix parsing")] {
        let output = run(&[
            "check",
            "--core-only",
            path.to_str().expect("path is UTF-8"),
        ]);
        assert!(
            output.status.success(),
            "{label} --core-only: status {:?}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{label} --core-only: unexpected stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn invalid_radix_panics_with_a_clear_message_at_runtime() {
    let fixture = fixture("radix-panics");
    let cases = [
        ("str", "u8::from_str_radix(\"1\", 37u32)"),
        ("bytes", "u8::from_ascii_radix(&[49u8][..], 0u32)"),
    ];
    for (name, call) in cases {
        let source = write(
            &fixture.root,
            &format!("{name}.sl"),
            &format!("func main() -> i32 {{ let _ = {call}; 0 }}\n"),
        );
        let output = run(&["run", source.to_str().expect("path is UTF-8"), "-O", "0"]);
        assert_eq!(
            output.status.code(),
            Some(101),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("panic: radix must be in 2..=36 at "),
            "{name}: {stderr}"
        );
    }
}

#[test]
fn invalid_radix_is_rejected_during_constant_evaluation() {
    let fixture = fixture("radix-const");
    let cases = [
        ("zero", "u8::from_str_radix(\"1\", 0u32)", "from_str_radix"),
        ("one", "u8::from_str_radix(\"1\", 1u32)", "from_str_radix"),
        ("high", "u8::from_str_radix(\"1\", 37u32)", "from_str_radix"),
        (
            "max",
            "u8::from_str_radix(\"1\", u32::MAX)",
            "from_str_radix",
        ),
        (
            "bytes",
            "u8::from_ascii_radix(&[49u8][..], 37u32)",
            "from_ascii_radix",
        ),
    ];
    for (name, call, callee) in cases {
        let source = format!(
            "const BAD: bool = match {call} {{\n\
               Result::Ok(_) => true,\n\
               Result::Err(_) => false,\n\
             }};\n\
             func main() {{ let _ = BAD; }}\n"
        );
        let path = write(&fixture.root, &format!("{name}.sl"), &source);
        let output = run(&["check", path.to_str().expect("path is UTF-8")]);
        assert!(
            !output.status.success(),
            "{name}: constant evaluation must reject the radix"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("E4027"), "{name}: {stderr}");
        assert!(
            stderr.contains("radix must be in 2..=36"),
            "{name}: {stderr}"
        );
        assert!(stderr.contains(callee), "{name}: {stderr}");
    }
}

#[test]
fn non_const_parsing_reports_the_constant_context_error() {
    let fixture = fixture("non-const");
    let path = write(
        &fixture.root,
        "parse.sl",
        "const PARSED: bool = \"1\".parse::<u8>().is_ok();\n\
         func main() { let _ = PARSED; }\n",
    );
    let output = run(&["check", path.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("E4011"), "{stderr}");
    assert!(stderr.contains("non-`const` function"), "{stderr}");
}
