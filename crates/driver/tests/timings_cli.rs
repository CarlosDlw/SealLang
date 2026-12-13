//! Acceptance tests for `--timings=macros`.
//!
//! The flag asks the compiler to report what the macro work cost. These tests
//! run the real binary: the text report, the `timings` object of the expansion
//! document, and the fact that a build which did not ask reports nothing.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A temporary source file removed on drop.
struct Source(PathBuf);

impl Source {
    fn new(name: &str, source: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-timings-{}-{}-{name}.sl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).expect("the source is writable");
        Self(path)
    }

    /// Runs the expansion with extra command-line flags.
    fn expand_with(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("expand")
            .args(extra)
            .arg(&self.0)
            .output()
            .expect("the compiler runs")
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A supermacro a program can run, so a measurement has work to report.
const ONE_SUPERMACRO: &str = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func forty_two(_input: Invocation) -> Outcome<Expr> {
  ok(Expansion::of(quote_text(\"40 + 2\")))
}

func main() -> i32 {
  forty_two!() as i32
}
";

#[test]
fn the_timings_object_appears_only_when_asked_for() {
    let source = Source::new("timings-json", ONE_SUPERMACRO);
    let plain = source.expand_with(&["--json"]);
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let without: serde_json::Value =
        serde_json::from_slice(&plain.stdout).expect("the output is one JSON document");
    assert!(
        without.get("timings").is_none(),
        "a document without the flag is a function of the program alone: {without}"
    );

    let output = source.expand_with(&["--json", "--timings=macros"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let document: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the output is one JSON document");
    let timings = document
        .get("timings")
        .expect("the flag asks for the measurement");
    let definitions = &timings["definitions"];
    assert!(
        definitions["compiled"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "the definition compiled: {timings}"
    );
    assert!(
        definitions["attempts"]
            .as_u64()
            .is_some_and(|attempts| attempts >= definitions["compiled"].as_u64().unwrap_or(0)),
        "every definition is an attempt: {timings}"
    );
    assert!(
        definitions["nanos"].as_u64().is_some_and(|nanos| nanos > 0),
        "compiling took time: {timings}"
    );
    assert_eq!(
        timings["invocations"]["runs"].as_u64(),
        Some(1),
        "the program makes one call: {timings}"
    );
    assert!(
        timings["invocations"]["nanos"].as_u64().is_some(),
        "running was measured: {timings}"
    );
    assert_eq!(timings["invocations"]["hits"].as_u64(), Some(0));
    assert!(
        timings["cost"]["steps"]
            .as_u64()
            .is_some_and(|steps| steps > 0),
        "the run charged steps: {timings}"
    );
    assert!(
        timings["output"]["retained_bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "the expansion left tokens behind: {timings}"
    );
    assert!(
        !document["records"]
            .as_array()
            .is_some_and(|records| records.is_empty()),
        "the records are still printed: {document}"
    );
}

#[test]
fn the_timings_report_names_every_phase() {
    let source = Source::new("timings-text", ONE_SUPERMACRO);
    let output = source.expand_with(&["--timings=macros"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8_lossy(&output.stderr);
    for line in ["compile-definitions", "run-invocations", "cost", "output"] {
        assert!(report.contains(line), "the report names `{line}`: {report}");
    }
    assert!(report.contains("runs 1, hits 0"), "{report}");
    let plain = source.expand_with(&[]);
    assert!(
        !String::from_utf8_lossy(&plain.stderr).contains("compile-definitions"),
        "a build that did not ask prints no report"
    );
}
