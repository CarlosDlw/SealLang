//! Discovering the tests one executable contains.

use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::error::TestError;
use crate::model::{Executable, Test};
use crate::process;

/// Maximum time a harness may take to list its tests.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum bytes accepted from `--list` before discovery fails.
///
/// Build metadata is the normal discovery path. This limit bounds the fallback
/// process so a runaway or incompatible harness cannot make the runner retain
/// unbounded output.
pub const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;

/// Bytes of `--list` standard error kept for a failure message.
const LIST_STDERR_LIMIT: usize = 64 * 1024;

/// Version of the test-index document emitted by the build.
const INDEX_VERSION: u32 = 1;

/// The outcome of discovering tests from harnesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryReport {
    /// The discovered tests in executable order.
    pub tests: Vec<Test>,
    /// Harnesses whose entries came from validated build metadata.
    pub metadata_harnesses: usize,
    /// Harness processes started with `--list`.
    pub list_invocations: usize,
}

#[derive(Deserialize)]
struct TestIndexDocument {
    version: u32,
    artifact: String,
    kind: String,
    entries: Vec<String>,
}

/// Discovers tests from metadata when valid, with a `--list` fallback.
pub fn discover(executables: &[Executable]) -> Result<Vec<Test>, TestError> {
    Ok(discover_report(executables)?.tests)
}

/// Discovers tests and reports how many harnesses used metadata or `--list`.
pub fn discover_report(executables: &[Executable]) -> Result<DiscoveryReport, TestError> {
    let mut report = DiscoveryReport {
        tests: Vec::new(),
        metadata_harnesses: 0,
        list_invocations: 0,
    };
    for executable in executables {
        let entries = match metadata_entries(executable) {
            Some(entries) => {
                report.metadata_harnesses += 1;
                entries
            }
            None => {
                report.list_invocations += 1;
                list_entries(executable)?
            }
        };
        for name in entries {
            report.tests.push(Test {
                package: executable.package.clone(),
                target: executable.target.clone(),
                executable: executable.path.clone(),
                name,
                kind: executable.kind,
            });
        }
    }
    Ok(report)
}

/// Returns metadata entries when the index is valid for this artifact.
fn metadata_entries(executable: &Executable) -> Option<Vec<String>> {
    let bytes = executable.test_index.as_deref()?;
    let document: TestIndexDocument = serde_json::from_slice(bytes).ok()?;
    if document.version != INDEX_VERSION || document.kind != executable.kind.as_str() {
        return None;
    }
    let expected = seal_cas::Digest::parse(&document.artifact).ok()?;
    let actual = seal_cas::Digest::of_file(&executable.path).ok()?;
    if actual != expected {
        return None;
    }
    let valid = document.entries.iter().all(|entry| {
        !entry.is_empty()
            && entry.trim() == entry
            && !entry.contains('\0')
            && !entry.contains('\n')
            && !entry.contains('\r')
    });
    valid.then_some(document.entries)
}

/// Runs `--list` with a bounded capture and parses the printed names.
fn list_entries(executable: &Executable) -> Result<Vec<String>, TestError> {
    let mut command = Command::new(&executable.path);
    command.arg("--list");
    let captured = process::run(
        command,
        Some(LIST_TIMEOUT),
        process::CapturePolicy::new(MAX_LIST_BYTES, LIST_STDERR_LIMIT),
    )
    .map_err(|error| {
        TestError::harness(
            executable.path.display().to_string(),
            format!("cannot start the harness: {error}"),
        )
    })?;
    if captured.timed_out {
        return Err(TestError::harness(
            executable.path.display().to_string(),
            "the harness did not answer `--list` before the timeout",
        ));
    }
    if captured.stdout.truncated {
        return Err(TestError::harness(
            executable.path.display().to_string(),
            format!(
                "`--list` output exceeded the {} MiB limit",
                MAX_LIST_BYTES / (1024 * 1024)
            ),
        ));
    }
    if !captured.status.success() {
        let detail = String::from_utf8_lossy(&captured.stderr.bytes);
        return Err(TestError::harness(
            executable.path.display().to_string(),
            format!(
                "`--list` exited with {}: {}",
                captured.status,
                detail.trim()
            ),
        ));
    }
    let text = String::from_utf8_lossy(&captured.stdout.bytes);
    let mut names = Vec::new();
    for line in text.lines() {
        let name = line.trim();
        if name.is_empty() {
            continue;
        }
        if name.contains('\0') {
            return Err(TestError::harness(
                executable.path.display().to_string(),
                "`--list` printed a name containing a NUL byte",
            ));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}
