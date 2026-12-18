//! End-to-end coverage for the aggregate and domain-restricted numeric methods.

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
        "seal-driver-numeric-methods-{}-{}-{name}",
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

fn assert_success(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label}: status {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{label}: unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn representative_methods_run_at_both_optimization_levels() {
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/091_numeric_methods.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&source)
            .arg("-O")
            .arg(level)
            .output()
            .expect("sealc runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn domains_hide_ascii_and_widening_methods_on_other_widths() {
    let fixture = fixture("domains");
    let ascii = write(
        &fixture.root,
        "ascii.sl",
        "func main() -> i32 { if 1u16.is_ascii_uppercase() { 1 } else { 0 } }\n",
    );
    let output = run(&["check", ascii.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3027"), "{diagnostics}");

    let widened = write(
        &fixture.root,
        "widened.sl",
        "func main() -> i32 { if 1u128.widening_mul(2u128) != 2 { 1 } else { 0 } }\n",
    );
    let output = run(&["check", widened.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3027"), "{diagnostics}");

    let pointer = write(
        &fixture.root,
        "pointer.sl",
        "func main() -> i32 { if 1usize.widening_mul(2usize) != 2 { 1 } else { 0 } }\n",
    );
    let output = run(&["check", pointer.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3027"), "{diagnostics}");
}

#[test]
fn byte_array_lengths_and_unsafe_contracts_are_checked() {
    let fixture = fixture("contracts");
    let wrong = write(
        &fixture.root,
        "wrong.sl",
        "func main() -> u16 { 0u16.from_be_bytes([1u8, 2u8, 3u8]) }\n",
    );
    let output = run(&["check", wrong.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3001"), "{diagnostics}");

    let unsafe_required = write(
        &fixture.root,
        "unsafe.sl",
        "func main() -> char { 65u8.as_ascii_unchecked() }\n",
    );
    let output = run(&["check", unsafe_required.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3070"), "{diagnostics}");

    let constant = write(
        &fixture.root,
        "constant.sl",
        "const C: char = unsafe { 200u8.as_ascii_unchecked() }; func main() {}\n",
    );
    let output = run(&["run", constant.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostics.contains("as_ascii_unchecked requires a value <= 0x7F"),
        "{diagnostics}"
    );

    let mutating = write(
        &fixture.root,
        "mutating.sl",
        "func main() { let raw = 97u8; raw.make_ascii_uppercase(); }\n",
    );
    let output = run(&["check", mutating.to_str().expect("path is UTF-8")]);
    assert!(!output.status.success());
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("E3029"), "{diagnostics}");
}

#[test]
fn pointer_sized_byte_arrays_follow_the_target_width() {
    let fixture = fixture("widths");
    let wide = write(
        &fixture.root,
        "wide.sl",
        "func main() -> i32 { let bytes: [u8; 8] = 0usize.to_be_bytes(); if bytes[7] == 0u8 { 0 } else { 1 } }\n",
    );
    let narrow = write(
        &fixture.root,
        "narrow.sl",
        "func main() -> i32 { let bytes: [u8; 4] = 0usize.to_be_bytes(); if bytes[3] == 0u8 { 0 } else { 1 } }\n",
    );
    assert_success(
        &run(&[
            "run",
            "--target=x86_64-unknown-linux-gnu",
            wide.to_str().expect("path is UTF-8"),
        ]),
        "64-bit pointer bytes",
    );
    assert!(
        !run(&[
            "check",
            "--target=x86_64-unknown-linux-gnu",
            narrow.to_str().expect("path is UTF-8"),
        ])
        .status
        .success()
    );
    assert_success(
        &run(&[
            "check",
            "--target=i686-unknown-linux-gnu",
            narrow.to_str().expect("path is UTF-8"),
        ]),
        "32-bit pointer bytes",
    );
    assert!(
        !run(&[
            "check",
            "--target=i686-unknown-linux-gnu",
            wide.to_str().expect("path is UTF-8"),
        ])
        .status
        .success()
    );
}
