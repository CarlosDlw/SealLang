//! Shared helpers for command-line acceptance and diagnostic tests.
//!
//! Every helper runs the real compiler binary, so a test observes exactly what
//! a user sees: the exit status and the rendered diagnostics.
//!
//! Each test binary uses a subset of these helpers, so an unused one in one
//! binary is expected and not dead code.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_FILE: AtomicU32 = AtomicU32::new(0);

/// A temporary `.sl` source file removed on drop.
pub(crate) struct SourceFile(PathBuf);

impl SourceFile {
    pub(crate) fn new(name: &str, source: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-diagnostics-{}-{}-{name}.sl",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).expect("the test source is writable");
        Self(path)
    }

    /// Returns the temporary path, for callers that build their own command.
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }

    /// Type-checks the file and captures the compiler output.
    pub(crate) fn check(&self) -> Output {
        self.check_with(&[])
    }

    /// Writes the API snapshot of the file and returns it parsed.
    pub(crate) fn api(&self) -> seal_api::ApiSnapshot {
        let output_path = self.0.with_extension("api.json");
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .args(["build", "--emit=api", "-o"])
            .arg(&output_path)
            .arg(&self.0)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let snapshot =
            seal_api::ApiSnapshot::read(&output_path).expect("the snapshot is valid JSON");
        let _ = std::fs::remove_file(&output_path);
        snapshot
    }

    /// Type-checks the file with extra compiler arguments.
    pub(crate) fn check_with(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("check")
            .args(arguments)
            .arg(&self.0)
            .output()
            .expect("the compiler runs")
    }
}

impl Drop for SourceFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Runs `source` and requires a compilation error with `code` and `fragment`.
///
/// Returns the captured output so a caller can pin further details such as an
/// exact source location.
pub(crate) fn reject(name: &str, source: &str, code: &str, fragment: &str) -> Output {
    let file = SourceFile::new(name, source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{name}: expected exit status 1, got {:?}: {stderr}",
        output.status
    );
    assert!(
        stderr.contains(&format!("error[{code}]")),
        "{name}: expected {code}, got: {stderr}"
    );
    assert!(
        stderr.contains(fragment),
        "{name}: expected {fragment:?} in: {stderr}"
    );
    assert!(
        stderr.contains("--> "),
        "{name}: the diagnostic has no rendered source location: {stderr}"
    );
    output
}

/// Returns a fresh directory for a multi-package plan, removed by the caller.
///
/// A plan file names its sources directly, so the fixture only has to own the
/// directory: a test writes each package's file next to the plan and passes the
/// paths to [`seal_plan::CompilePlan`].
pub(crate) fn package_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "seal-driver-packages-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the package directory is created");
    root
}
