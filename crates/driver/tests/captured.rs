//! Captured driver output must match a direct invocation byte for byte.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-captured-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the temporary directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compare(direct_arguments: &[String]) -> seal_driver::CapturedRun {
    let direct = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(direct_arguments)
        .output()
        .expect("the direct compiler runs");
    let mut argv: Vec<OsString> = vec![OsString::from("sealc")];
    argv.extend(direct_arguments.iter().map(OsString::from));
    let captured = seal_driver::run_captured(argv);
    assert_eq!(
        captured.exit_code,
        u8::try_from(direct.status.code().expect("exit code")).expect("exit code fits u8"),
        "captured exit code differs from the direct invocation"
    );
    assert_eq!(
        captured.stdout, direct.stdout,
        "captured stdout differs from the direct invocation"
    );
    assert_eq!(
        captured.stderr, direct.stderr,
        "captured stderr differs from the direct invocation"
    );
    captured
}

fn write_source(dir: &TempDir, name: &str, text: &str) -> String {
    let path = dir.path().join(name);
    fs::write(&path, text).expect("the source is written");
    path.display().to_string()
}

#[test]
fn captured_warning_matches_direct_output_in_both_colors() {
    let dir = TempDir::new("warning");
    let source = write_source(
        &dir,
        "warning.sl",
        "deprecated(since: \"0.2.0\", replacement: \"new_api\")\nfunc old_api() {}\n\nfunc main() {\n  old_api();\n}\n",
    );
    let plain = compare(&[
        "check".to_owned(),
        "--color=never".to_owned(),
        source.clone(),
    ]);
    assert_eq!(plain.exit_code, 0);
    let stderr = String::from_utf8_lossy(&plain.stderr);
    assert!(stderr.contains("warning[deprecated]"), "{stderr}");
    assert!(!stderr.contains('\u{1b}'), "no ANSI without color");

    let colored = compare(&["check".to_owned(), "--color=always".to_owned(), source]);
    assert_eq!(colored.exit_code, 0);
    assert!(
        String::from_utf8_lossy(&colored.stderr).contains('\u{1b}'),
        "colored output has ANSI escapes"
    );
}

#[test]
fn captured_failure_matches_direct_output() {
    let dir = TempDir::new("failure");
    let source = write_source(
        &dir,
        "failure.sl",
        "func main() -> i32 {\n  let value: i32 = true;\n  value\n}\n",
    );
    let captured = compare(&["check".to_owned(), "--color=never".to_owned(), source]);
    assert_eq!(captured.exit_code, 1);
    assert!(
        String::from_utf8_lossy(&captured.stderr).contains("error[E3001]"),
        "the failure diagnostic is captured"
    );
}

#[test]
fn captured_json_remap_and_max_errors_match_direct_output() {
    let dir = TempDir::new("json");
    let source = write_source(
        &dir,
        "errors.sl",
        "func first() -> i32 {\n  let a: i32 = true;\n  let b: i32 = true;\n  a\n}\n",
    );
    let remap = format!("{}=<project>", dir.path().display());
    let arguments: Vec<String> = vec![
        "check".to_owned(),
        "--error-format=json".to_owned(),
        "--color=always".to_owned(),
        "--max-errors".to_owned(),
        "1".to_owned(),
        "--remap-path-prefix".to_owned(),
        remap,
        source,
    ];
    let captured = compare(&arguments);
    assert_eq!(captured.exit_code, 1);
    let stdout = String::from_utf8_lossy(&captured.stdout);
    assert!(stdout.contains("<project>/errors.sl"), "{stdout}");
    let mut lines = stdout.lines();
    let first = lines.next().expect("one JSON diagnostic");
    let value: serde_json::Value = serde_json::from_str(first).expect("JSON line");
    assert_eq!(value["level"], "error");
    assert_eq!(value["code"], "E3001");
    assert!(
        !lines.any(|line| line.contains("E3001")),
        "max-errors stops after one error"
    );
}

#[test]
fn captured_help_and_version_match_direct_output() {
    let version = compare(&["version".to_owned()]);
    assert_eq!(version.exit_code, 0);
    assert!(!version.stdout.is_empty());
    let help = compare(&["--help".to_owned()]);
    assert_eq!(help.exit_code, 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: sealc"));
}
