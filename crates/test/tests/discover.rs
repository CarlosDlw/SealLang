//! Metadata-first test discovery and bounded `--list` fallback.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_test::{Executable, Kind};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Script {
    directory: PathBuf,
    path: PathBuf,
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Script {
    fn new(name: &str, body: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "seal-test-discover-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("temporary directory");
        let path = directory.join("harness");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
        let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("permissions");
        Self { directory, path }
    }

    fn executable(&self, kind: Kind, test_index: Option<Vec<u8>>) -> Executable {
        Executable {
            package: "fixture".to_owned(),
            target: "unit".to_owned(),
            path: self.path.clone(),
            kind,
            test_index,
        }
    }

    fn index(&self, kind: Kind, entries: &[&str]) -> Vec<u8> {
        let artifact = seal_cas::Digest::of_file(&self.path)
            .expect("digest")
            .to_hex();
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "artifact": artifact,
            "kind": kind.as_str(),
            "entries": entries,
        }))
        .expect("index JSON")
    }

    fn marker(&self) -> PathBuf {
        self.path.with_file_name("harness.started")
    }
}

fn names(executables: &[Executable]) -> Vec<String> {
    seal_test::discover(executables)
        .expect("discovery")
        .into_iter()
        .map(|test| test.name)
        .collect()
}

#[test]
fn metadata_names_match_list_output() {
    let script = Script::new(
        "parity",
        "if [ \"$1\" = \"--list\" ]; then printf 'root::one\\nmodule::two\\n'; exit 0; fi\nexit 9",
    );
    let listed = names(&[script.executable(Kind::Test, None)]);
    let indexed = names(&[script.executable(
        Kind::Test,
        Some(script.index(Kind::Test, &["root::one", "module::two"])),
    )]);
    assert_eq!(listed, ["root::one", "module::two"]);
    assert_eq!(indexed, listed);
}

#[test]
fn valid_metadata_does_not_start_the_harness() {
    let script = Script::new("metadata-only", "touch \"$0.started\"\nexit 9");
    let marker = script.marker();
    let executable = script.executable(
        Kind::Test,
        Some(script.index(Kind::Test, &["root::one", "two"])),
    );
    let report = seal_test::discover_report(&[executable]).expect("discovery");
    assert_eq!(
        report
            .tests
            .iter()
            .map(|test| test.name.as_str())
            .collect::<Vec<_>>(),
        ["root::one", "two"]
    );
    assert_eq!(report.metadata_harnesses, 1);
    assert_eq!(report.list_invocations, 0);
    assert!(!marker.exists(), "discovery launched the harness");
}

#[test]
fn absent_corrupt_and_foreign_metadata_fall_back_to_list() {
    let script = Script::new(
        "fallback",
        "if [ \"$1\" = \"--list\" ]; then echo 'fallback::test'; exit 0; fi\nexit 9",
    );
    let other = Script::new("foreign", "exit 0");
    let cases = [
        ("absent", None),
        ("corrupt", Some(b"{not json".to_vec())),
        (
            "wrong kind",
            Some(script.index(Kind::Bench, &["fallback::test"])),
        ),
        (
            "foreign artifact",
            Some(foreign_index(&other, Kind::Test, &["fallback::test"])),
        ),
    ];
    for (label, test_index) in cases {
        let report =
            seal_test::discover_report(&[script.executable(Kind::Test, test_index)]).expect(label);
        assert_eq!(report.tests.len(), 1, "{label}");
        assert_eq!(report.tests[0].name, "fallback::test", "{label}");
        assert_eq!(report.metadata_harnesses, 0, "{label}");
        assert_eq!(report.list_invocations, 1, "{label}");
    }
}

fn foreign_index(script: &Script, kind: Kind, entries: &[&str]) -> Vec<u8> {
    script.index(kind, entries)
}

#[test]
fn list_output_over_the_limit_is_a_clear_error() {
    let too_many = seal_test::MAX_LIST_BYTES + 1;
    let script = Script::new("huge-list", &format!("yes x | head -c {too_many}"));
    let error = seal_test::discover(&[script.executable(Kind::Test, None)])
        .expect_err("the huge list must fail");
    assert_eq!(error.code(), "E8101");
    assert!(
        error.to_string().contains("64 MiB"),
        "the error names the limit: {error}"
    );
}

#[test]
fn empty_harnesses_discover_no_tests() {
    let script = Script::new("empty", "touch \"$0.started\"\nexit 0");
    let marker = script.marker();
    let executable = script.executable(Kind::Test, Some(script.index(Kind::Test, &[])));
    let report = seal_test::discover_report(&[executable]).expect("metadata discovery");
    assert!(report.tests.is_empty());
    assert_eq!(report.metadata_harnesses, 1);
    assert_eq!(report.list_invocations, 0);
    assert!(!marker.exists());

    let report =
        seal_test::discover_report(&[script.executable(Kind::Test, None)]).expect("list discovery");
    assert!(report.tests.is_empty());
    assert_eq!(report.metadata_harnesses, 0);
    assert_eq!(report.list_invocations, 1);
    assert!(marker.exists());
}

#[test]
fn bench_kind_is_validated_too() {
    let script = Script::new("bench", "exit 0");
    let executable = script.executable(
        Kind::Bench,
        Some(script.index(Kind::Bench, &["work::bench"])),
    );
    let report = seal_test::discover_report(&[executable]).expect("bench discovery");
    assert_eq!(report.tests[0].name, "work::bench");
    assert_eq!(report.metadata_harnesses, 1);
    assert_eq!(report.list_invocations, 0);
}
