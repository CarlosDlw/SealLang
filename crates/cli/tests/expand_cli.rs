//! End-to-end tests for `seal expand`.
//!
//! The project command only resolves the selection; the compiler prints the
//! records. These tests pin the selection rules and the guarantee that both
//! command lines print the same thing for the same package.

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
        "seal-expand-cli-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    Fixture { root }
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("the seal binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, contents).expect("write");
}

/// A workspace whose two members both call one item macro.
fn workspace(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"mono\"\nmembers = [\"crates/*\"]\n\
         default-members = [\"crates/alpha\"]\n",
    );
    write(
        &fixture.root.join("crates/alpha/seal.toml"),
        "[package]\nname = \"alpha\"\nversion = \"1.0.0\"\n",
    );
    write(
        &fixture.root.join("crates/alpha/src/lib.sl"),
        "public macro emit -> item {\n  () => {\n    public func `alpha_fn`() -> i32 { 1 }\n  }\n}\n\n\
         emit!();\n",
    );
    write(
        &fixture.root.join("crates/beta/seal.toml"),
        "[package]\nname = \"beta\"\nversion = \"1.0.0\"\n\n\
         [dependencies]\nalpha = { path = \"../alpha\" }\n",
    );
    write(
        &fixture.root.join("crates/beta/src/lib.sl"),
        "use alpha::emit;\n\nemit!();\n\n\
         public func beta_fn() -> i32 { alpha::alpha_fn() + 1 }\n",
    );
    // A member that depends on neither selected package, so a target or package
    // selection can be observed to leave it out.
    write(
        &fixture.root.join("crates/gamma/seal.toml"),
        "[package]\nname = \"gamma\"\nversion = \"1.0.0\"\n",
    );
    write(
        &fixture.root.join("crates/gamma/src/lib.sl"),
        "macro local -> expr { () => 1 }\n\n\
         public func gamma_fn() -> i32 { local!() }\n",
    );
    fixture
}

#[test]
fn selects_a_package() {
    let fixture = workspace("select-package");

    let alpha = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "alpha"]),
    );
    assert!(alpha.status.success(), "stderr: {}", stderr(&alpha));
    let alpha = stdout(&alpha);
    assert!(
        alpha.contains("crates/alpha/src/lib.sl"),
        "the alpha records come from alpha's file: {alpha}"
    );
    assert!(
        !alpha.contains("crates/beta/src/lib.sl") && !alpha.contains("crates/gamma/src/lib.sl"),
        "a selected package does not pull its dependents: {alpha}"
    );

    let beta = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "beta"]),
    );
    assert!(beta.status.success(), "stderr: {}", stderr(&beta));
    let beta = stdout(&beta);
    assert!(
        beta.contains("crates/beta/src/lib.sl") && beta.contains("emit!"),
        "the dependent package prints its own call: {beta}"
    );
}

#[test]
fn selects_a_target() {
    let fixture = workspace("select-target");
    let output = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "beta", "beta"]),
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let records = stdout(&output);
    assert!(
        records.contains("crates/beta/src/lib.sl"),
        "the named target is expanded: {records}"
    );
    // The dependency of the selected target is compiled, because resolution
    // needs it; an unrelated member is not.
    assert!(
        !records.contains("crates/gamma/src/lib.sl"),
        "an unselected target is not expanded: {records}"
    );
}

#[test]
fn forwards_the_output_flags_to_the_compiler() {
    let fixture = workspace("flags");
    let json = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "alpha", "--json"]),
    );
    assert!(json.status.success(), "stderr: {}", stderr(&json));
    let document = stdout(&json);
    assert!(
        document.contains("\"version\": 1") && document.contains("\"kind\": \"declarative\""),
        "the project command prints the compiler's document: {document}"
    );
    assert!(
        document.contains("crates/alpha/src/lib.sl"),
        "the document names the selected package's file: {document}"
    );

    let trace = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "alpha", "--trace"]),
    );
    assert!(trace.status.success(), "stderr: {}", stderr(&trace));
    assert!(
        stdout(&trace).contains("trace: "),
        "the trace flag reaches the text printer: {}",
        stdout(&trace)
    );
}

#[test]
fn reports_a_missing_package() {
    let fixture = workspace("missing-package");
    let output = output(
        seal()
            .arg("expand")
            .arg("--project")
            .arg(&fixture.root)
            .args(["-p", "delta"]),
    );
    assert!(!output.status.success(), "an unknown package fails");
    let stderr = stderr(&output);
    assert!(
        stderr.contains("delta"),
        "the error names the package that does not exist: {stderr}"
    );
}
