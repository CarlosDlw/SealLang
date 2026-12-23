//! End-to-end tests for cached `seal check`, `lint`, and `affected --run`.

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
        "seal-cli-check-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temporary root");
    Fixture { root }
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("the seal binary runs")
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, contents).expect("write");
}

fn warning_fixture(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"checkdemo\"\nversion = \"0.1.0\"\n\n\
         [targets.demo]\nkind = \"lib\"\nsources = [\"src/lib.sl\"]\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "deprecated(since: \"0.2.0\", replacement: \"new_api\")\n\
         public func old_api() {}\n\n\
         public func current() {\n  old_api();\n}\n",
    );
    fixture
}

fn error_fixture(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"errdemo\"\nversion = \"0.1.0\"\n\n\
         [targets.demo]\nkind = \"lib\"\nsources = [\"src/lib.sl\"]\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func first() -> i32 {\n  let a: i32 = true;\n  a\n}\n\n\
         public func second() -> i32 {\n  let b: i32 = true;\n  b\n}\n",
    );
    fixture
}

fn run_twice(root: &Path, arguments: &[String]) -> (Output, Output) {
    let run = || {
        let mut command = seal();
        command.arg("--project").arg(root);
        command.args(arguments);
        output(&mut command)
    };
    let first = run();
    let second = run();
    assert_eq!(
        first.status.code(),
        second.status.code(),
        "cold and warm exit codes differ: {:?} vs {:?}\nstderr cold: {}\nstderr warm: {}",
        first.status.code(),
        second.status.code(),
        String::from_utf8_lossy(&first.stderr),
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        first.stdout,
        second.stdout,
        "cold and warm stdout differ:\n{}\n---\n{}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&second.stdout)
    );
    assert_eq!(
        first.stderr,
        second.stderr,
        "cold and warm stderr differ:\n{}\n---\n{}",
        String::from_utf8_lossy(&first.stderr),
        String::from_utf8_lossy(&second.stderr)
    );
    (first, second)
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn action_record_count(root: &Path) -> usize {
    fn walk(directory: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return 0;
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path)
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                {
                    1
                } else {
                    0
                }
            })
            .sum()
    }
    walk(&root.join("seal/cache/actions"))
}

#[test]
fn check_output_replays_byte_identically_for_every_presentation_mode() {
    let fixture = warning_fixture("modes");
    let root = &fixture.root;

    let (human, _) = run_twice(root, &args(&["check"]));
    assert_success(&human);
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("Checking checkdemo demo"), "{stdout}");
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(stderr.contains("warning[deprecated]"), "{stderr}");
    assert!(!stderr.contains('\u{1b}'), "piped output has no ANSI color");

    let (json, _) = run_twice(root, &args(&["check", "--message-format=json"]));
    assert_success(&json);
    let json_stdout = String::from_utf8_lossy(&json.stdout);
    assert!(
        json_stdout.contains("\"level\":\"warning\""),
        "{json_stdout}"
    );
    assert!(
        !json_stdout.contains("Checking "),
        "JSON output has no status header"
    );

    let (quiet, _) = run_twice(root, &args(&["check", "--quiet"]));
    assert_success(&quiet);
    assert!(quiet.stdout.is_empty(), "quiet writes no status");
    assert!(String::from_utf8_lossy(&quiet.stderr).contains("warning[deprecated]"));

    let (colored, _) = run_twice(root, &args(&["check", "--color=always"]));
    assert_success(&colored);
    assert!(
        String::from_utf8_lossy(&colored.stderr).contains('\u{1b}'),
        "forced color emits ANSI escapes"
    );

    let remap = format!("{}=<project>", root.display());
    let (remapped, _) = run_twice(
        root,
        &["check".to_owned(), "--remap-path-prefix".to_owned(), remap],
    );
    assert_success(&remapped);
    let stderr = String::from_utf8_lossy(&remapped.stderr);
    assert!(stderr.contains("<project>/src/lib.sl"), "{stderr}");

    let (denied, _) = run_twice(root, &args(&["lint", "--deny", "deprecated"]));
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("error[deprecated]"));

    let (denied_group, _) = run_twice(root, &args(&["lint", "--deny", "warnings"]));
    assert_eq!(denied_group.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied_group.stderr).contains("denied by `--deny-warnings`"));

    let (lint_json, _) = run_twice(root, &args(&["lint", "--json", "--deny", "deprecated"]));
    assert_eq!(lint_json.status.code(), Some(1));
    let report: serde_json::Value =
        serde_json::from_slice(&lint_json.stdout).expect("lint output is JSON");
    assert_eq!(report["status"], "denied");
    assert!(String::from_utf8_lossy(&lint_json.stderr).contains("error[deprecated]"));

    assert!(
        !root.join("seal/target").exists(),
        "check and lint create no project target files"
    );
}

#[test]
fn check_errors_and_max_errors_replay_byte_identically() {
    let fixture = error_fixture("errors");
    let (failed, _) = run_twice(&fixture.root, &args(&["check"]));
    assert_eq!(failed.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("error[E3001]"), "{stderr}");
    assert!(stderr.contains("could not check"), "{stderr}");

    let limited = args(&["check", "--max-errors", "1"]);
    let (limited, _) = run_twice(&fixture.root, &limited);
    assert_eq!(limited.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&limited.stderr);
    assert_eq!(
        stderr.matches("error[E3001]").count(),
        1,
        "max-errors stops after one diagnostic: {stderr}"
    );
}

#[test]
fn check_codegen_is_cached_under_its_own_key() {
    let fixture = warning_fixture("codegen");
    let (normal, _) = run_twice(&fixture.root, &args(&["check"]));
    assert_success(&normal);
    let before = action_record_count(&fixture.root);
    assert_eq!(before, 1, "the warm check reuses one record");

    let (codegen, _) = run_twice(&fixture.root, &args(&["check", "--check-codegen"]));
    assert_success(&codegen);
    assert!(String::from_utf8_lossy(&codegen.stderr).contains("warning[deprecated]"));
    assert_eq!(
        action_record_count(&fixture.root),
        before + 1,
        "check-codegen uses a distinct cache key"
    );
    assert!(!fixture.root.join("seal/target").exists());
}

#[test]
fn parallel_check_matches_serial_output_and_the_budget_limits_jobs() {
    let fixture = fixture("parallel");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"twodemo\"\nversion = \"0.1.0\"\n\n\
         [targets.alpha]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/alpha.sl\"]\n\n\
         [targets.beta]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/beta.sl\"]\n",
    );
    write(
        &fixture.root.join("src/alpha.sl"),
        "deprecated(since: \"0.2.0\")\nfunc old() {}\n\n\
         func main() -> i32 {\n  old();\n  0\n}\n",
    );
    write(
        &fixture.root.join("src/beta.sl"),
        "deprecated(since: \"0.3.0\")\nfunc old() {}\n\n\
         func main() -> i32 {\n  old();\n  1\n}\n",
    );

    let mut serial_command = seal();
    serial_command.arg("--project").arg(&fixture.root).args([
        "check",
        "--jobs",
        "1",
        "--memory-budget",
        "4096",
        "--no-cache",
    ]);
    let serial = output(&mut serial_command);
    assert_success(&serial);
    let mut parallel_command = seal();
    parallel_command.arg("--project").arg(&fixture.root).args([
        "check",
        "--jobs",
        "4",
        "--memory-budget",
        "4096",
        "--no-cache",
    ]);
    let parallel = output(&mut parallel_command);
    assert_success(&parallel);
    assert_eq!(
        serial.stdout, parallel.stdout,
        "parallel status/order matches serial"
    );
    assert_eq!(
        serial.stderr, parallel.stderr,
        "parallel diagnostics match serial"
    );
    let stdout = String::from_utf8_lossy(&parallel.stdout);
    let alpha = stdout.find("Checking twodemo alpha").expect("alpha header");
    let beta = stdout.find("Checking twodemo beta").expect("beta header");
    assert!(alpha < beta, "targets keep selection order: {stdout}");

    let mut budgeted = seal();
    budgeted.arg("--project").arg(&fixture.root).args([
        "check",
        "--jobs",
        "4",
        "--memory-budget",
        "600",
        "--no-cache",
        "--verbose",
    ]);
    let budgeted = output(&mut budgeted);
    assert_success(&budgeted);
    let stderr = String::from_utf8_lossy(&budgeted.stderr);
    assert!(
        stderr.contains("requested 4 job(s), but the memory budget allows 1; using 1"),
        "{stderr}"
    );
    assert!(stderr.contains("effective jobs: 1"), "{stderr}");
    assert!(!fixture.root.join("seal/target").exists());
}
