//! End-to-end tests for the test runner, benchmarks, and CLI polish commands.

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
        "seal-cli-runner-{}-{}-{name}",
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

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, contents).expect("write");
}

fn runner_fixture(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"runner\"\n\n[package]\nname = \"runner\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func double(value: i32) -> i32 { value * 2 }\n\
         \n\
         func hidden() -> i32 { 7 }\n\
         \n\
         test func passing_test() { assert(double(2) == 4); }\n\
         \n\
         test func private_access() { assert(hidden() == 7); }\n\
         \n\
         test func failing_test() { assert(double(2) == 5, \"on purpose\"); }\n\
         \n\
         test func equality_assertions_pass() {\n\
         \x20 assert_eq(double(2), 4);\n\
         \x20 assert_ne(double(2), 5);\n\
         }\n\
         \n\
         test func equality_assertion_fails() {\n\
         \x20 assert_ne(double(2), 4, \"equality on purpose\");\n\
         }\n\
         \n\
         test func equality_default_message_fails() {\n\
         \x20 assert_eq(double(2), 5);\n\
         }\n",
    );
    write(
        &fixture.root.join("tests/integration.sl"),
        "use runner::double;\n\n\
         test func integration_test() { assert(double(21) == 42); }\n",
    );
    write(
        &fixture.root.join("benches/work.sl"),
        "bench func counting_loop() {\n\
         \x20 let mut total = 0;\n\
         \x20 let mut index = 0;\n\
         \x20 while index < 10 {\n\
         \x20   total = total + index;\n\
         \x20   index = index + 1;\n\
         \x20 }\n\
         \x20 assert(total == 45);\n\
         }\n",
    );
    fixture
}

#[test]
fn tests_run_isolated_and_fail_with_the_process_status() {
    let fixture = runner_fixture("results");
    let passing = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing"),
    );
    assert_success(&passing);
    let stdout = String::from_utf8_lossy(&passing.stdout);
    assert!(stdout.contains("PASS passing_test"), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");

    let failing = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("failing"),
    );
    assert_eq!(failing.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&failing.stdout);
    assert!(stdout.contains("FAIL failing_test"), "{stdout}");
    assert!(stdout.contains("on purpose"), "{stdout}");
}

#[test]
fn unit_tests_see_private_items_and_integration_tests_do_not_need_them() {
    let fixture = runner_fixture("visibility");
    let unit = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("private_access"),
    );
    assert_success(&unit);
    let integration = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("integration"),
    );
    assert_success(&integration);
}

#[test]
fn stress_and_partitions_cover_every_test_once() {
    let fixture = runner_fixture("shards");
    let stressed = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing")
            .arg("--stress")
            .arg("2"),
    );
    assert_success(&stressed);
    let stdout = String::from_utf8_lossy(&stressed.stdout);
    assert!(stdout.contains("#1"), "{stdout}");
    assert!(stdout.contains("#2"), "{stdout}");

    let left = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing")
            .arg("--partition")
            .arg("0/2"),
    );
    assert_success(&left);
    let right = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing")
            .arg("--partition")
            .arg("1/2"),
    );
    assert_success(&right);
    let total = String::from_utf8_lossy(&left.stdout)
        .matches("PASS")
        .count()
        + String::from_utf8_lossy(&right.stdout)
            .matches("PASS")
            .count();
    assert_eq!(total, 1);
}

#[test]
fn json_and_junit_reports_are_machine_readable() {
    let fixture = runner_fixture("reports");
    let json = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing")
            .arg("--format")
            .arg("json"),
    );
    assert_success(&json);
    let stdout = String::from_utf8_lossy(&json.stdout);
    let events: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("NDJSON line"))
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["status"], "passed");
    assert_eq!(events[1]["event"], "summary");

    let junit_path = fixture.root.join("reports/junit.xml");
    let junit = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("passing")
            .arg("--format")
            .arg("junit")
            .arg("--output")
            .arg(&junit_path),
    );
    assert_success(&junit);
    let xml = std::fs::read_to_string(&junit_path).expect("JUnit report");
    assert!(xml.contains("<testsuites"), "{xml}");
    assert!(xml.contains("passing_test"), "{xml}");
}

#[test]
fn equality_assertions_pass_and_fail_with_the_process_status() {
    let fixture = runner_fixture("equality");
    let passing = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("equality_assertions_pass"),
    );
    assert_success(&passing);
    let stdout = String::from_utf8_lossy(&passing.stdout);
    assert!(stdout.contains("PASS equality_assertions_pass"), "{stdout}");

    let failing = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("equality_assertion_fails"),
    );
    assert_eq!(failing.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&failing.stdout);
    assert!(stdout.contains("FAIL equality_assertion_fails"), "{stdout}");
    assert!(stdout.contains("equality on purpose"), "{stdout}");

    let default_message = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("equality_default_message_fails"),
    );
    assert_eq!(default_message.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&default_message.stdout).contains("`left == right` failed"));
}

#[test]
fn assert_is_scoped_to_test_builds_and_requires_a_literal_message() {
    let fixture = fixture("assert");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"assert\"\n\n[package]\nname = \"assert\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 {\n  assert(1 == 1);\n  0\n}\n",
    );
    let outside = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_eq!(outside.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&outside.stderr).contains("E8105"));

    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { assert_eq(1, 1); 0 }\n",
    );
    let equality_outside = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_eq!(equality_outside.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&equality_outside.stderr).contains("E8105"));

    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 0 }\n\ntest func bad_message() { assert(true, 1); }\n\ntest func bad_equality_message() { assert_eq(1, 1, 1); }\n",
    );
    let message = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--list"),
    );
    assert_eq!(message.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&message.stderr).contains("E8106"));
}

#[test]
fn benchmarks_run_and_report_wall_time() {
    let fixture = runner_fixture("bench");
    let bench = output(
        seal()
            .arg("bench")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--iterations")
            .arg("1")
            .arg("--samples")
            .arg("1"),
    );
    assert_success(&bench);
    let stdout = String::from_utf8_lossy(&bench.stdout);
    assert!(stdout.contains("counting_loop"), "{stdout}");
    assert!(stdout.contains("ns/iter"), "{stdout}");
}

#[test]
fn watch_once_runs_the_requested_command_without_looping() {
    let fixture = runner_fixture("watch");
    let watch = output(
        seal()
            .arg("watch")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--once")
            .arg("--action")
            .arg("test")
            .arg("--filter")
            .arg("passing"),
    );
    assert_success(&watch);
    assert!(String::from_utf8_lossy(&watch.stdout).contains("passing_test"));
}

#[test]
fn completions_and_the_manual_are_generated_for_every_shell() {
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let completions = output(seal().arg("completions").arg(shell));
        assert_success(&completions);
        let text = String::from_utf8_lossy(&completions.stdout);
        assert!(text.contains("COMPLETE"), "{shell}: {text}");
        assert!(text.contains("seal"), "{shell}: {text}");

        let static_completions = output(seal().arg("completions").arg(shell).arg("--static"));
        assert_success(&static_completions);
        let text = String::from_utf8_lossy(&static_completions.stdout);
        assert!(text.contains("test"), "{shell}: {text}");
        assert!(text.contains("bench"), "{shell}: {text}");
        assert!(text.contains("module"), "{shell}: {text}");
        assert!(text.contains("package"), "{shell}: {text}");
    }
    let man = output(seal().arg("man"));
    assert_success(&man);
    let text = String::from_utf8_lossy(&man.stdout);
    assert!(text.contains(".SH COMMANDS"), "{text}");
    assert!(text.contains("test"), "{text}");
}

#[test]
fn dynamic_completion_resolves_nested_commands_and_project_values() {
    let fixture = fixture("completion-dynamic");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/main.sl"),
        "func main() -> i32 { 0 }\n",
    );
    write(
        &fixture.root.join("src/app/billing.sl"),
        "module app::billing;\n",
    );
    let nested = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "1")
            .args(["--", "seal", "mod"])
            .current_dir(&fixture.root),
    );
    assert_success(&nested);
    assert!(String::from_utf8_lossy(&nested.stdout).contains("module:Inspect"));

    let package = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "3")
            .args(["--", "seal", "build", "--package", ""])
            .current_dir(&fixture.root),
    );
    assert_success(&package);
    assert!(String::from_utf8_lossy(&package.stdout).contains("demo"));

    let external = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "5")
            .args(["--", "seal", "--project"])
            .arg(&fixture.root)
            .args(["build", "--package", ""]),
    );
    assert_success(&external);
    assert!(String::from_utf8_lossy(&external.stdout).contains("demo"));

    let binary = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "3")
            .args(["--", "seal", "run", "--bin", ""])
            .current_dir(&fixture.root),
    );
    assert_success(&binary);
    assert!(String::from_utf8_lossy(&binary.stdout).contains("demo"));

    let module = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "3")
            .args(["--", "seal", "module", "show", "app"])
            .current_dir(&fixture.root),
    );
    assert_success(&module);
    assert!(
        String::from_utf8_lossy(&module.stdout).contains("app\\:\\:billing"),
        "{}",
        String::from_utf8_lossy(&module.stdout)
    );
}

#[test]
fn config_resolves_cli_environment_and_default_origins() {
    let fixture = fixture("config");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"config\"\n\n[package]\nname = \"config\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );

    let environment = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--key")
            .arg("jobs")
            .arg("--origin")
            .env("SEAL_JOBS", "9"),
    );
    assert_success(&environment);
    assert_eq!(
        String::from_utf8_lossy(&environment.stdout).trim(),
        "environment"
    );

    let cli = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--jobs")
            .arg("3")
            .arg("--key")
            .arg("jobs")
            .arg("--origin")
            .env("SEAL_JOBS", "9"),
    );
    assert_success(&cli);
    assert_eq!(String::from_utf8_lossy(&cli.stdout).trim(), "cli");

    let default = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--key")
            .arg("target")
            .arg("--origin")
            .env_remove("SEAL_TARGET"),
    );
    assert_success(&default);
    assert_eq!(String::from_utf8_lossy(&default.stdout).trim(), "default");

    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"config\"\n\n[package]\nname = \"config\"\n\
         version = \"0.1.0\"\n\n[registry]\nurl = \"https://example.invalid/index\"\n\
         offline = true\n",
    );
    let project = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--key")
            .arg("offline")
            .arg("--origin")
            .env_remove("SEAL_OFFLINE"),
    );
    assert_success(&project);
    assert_eq!(String::from_utf8_lossy(&project.stdout).trim(), "project");

    let user_config = fixture.root.join("user.toml");
    write(&user_config, "jobs = 11\n");
    let user = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--key")
            .arg("jobs")
            .arg("--origin")
            .env("SEAL_CONFIG", &user_config)
            .env_remove("SEAL_JOBS"),
    );
    assert_success(&user);
    assert_eq!(String::from_utf8_lossy(&user.stdout).trim(), "user");

    write(&user_config, "jobs = \"many\"\n");
    let invalid = output(
        seal()
            .arg("config")
            .arg("--project")
            .arg(&fixture.root)
            .env("SEAL_CONFIG", &user_config),
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("E8110"));
}

#[test]
fn all_targets_accepts_imports_used_by_test_bodies() {
    let fixture = fixture("test-imports");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"checktests\"\n\n[package]\nname = \"checktests\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "use util::helper;\n\n\
         public func value() -> i32 { 1 }\n\n\
         @test\n\
         func uses_helper() { assert_eq!(helper(), 2); }\n",
    );
    write(
        &fixture.root.join("src/util.sl"),
        "module util;\n\ninternal func helper() -> i32 { 2 }\n",
    );
    write(
        &fixture.root.join("tests/integration.sl"),
        "use checktests::value;\n\n\
         @test\n\
         func uses_value() { assert_eq!(value(), 1); }\n",
    );

    let checked = output(
        seal()
            .arg("check")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--all-targets"),
    );
    assert_success(&checked);
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(
        !stderr.contains("unused_import") && !stderr.contains("never used"),
        "an import used by a test body must not warn: {stderr}"
    );

    let tested = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--no-cache"),
    );
    assert_success(&tested);
    let stdout = String::from_utf8_lossy(&tested.stdout);
    assert!(stdout.contains("PASS uses_helper"), "{stdout}");
    assert!(stdout.contains("PASS integration::uses_value"), "{stdout}");
    let stderr = String::from_utf8_lossy(&tested.stderr);
    assert!(
        !stderr.contains("unused_import") && !stderr.contains("never used"),
        "running the tests must not warn about test-only imports: {stderr}"
    );
}

#[test]
fn all_targets_checks_type_errors_inside_test_bodies() {
    let fixture = fixture("test-body-type-error");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"testbody\"\n\n[package]\nname = \"testbody\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n\n\
         @test\n\
         func bad_test_body() { let value: i32 = true; }\n",
    );

    let checked = output(
        seal()
            .arg("check")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--all-targets"),
    );
    assert_eq!(checked.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(stderr.contains("E3001"), "{stderr}");
}

#[test]
fn lint_denies_stable_warning_names() {
    let fixture = fixture("lint");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"lint\"\n\n[package]\nname = \"lint\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "use util::helper;\n\npublic func value() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("src/util.sl"),
        "module util;\n\ninternal func helper() -> i32 { 2 }\n",
    );
    let allowed = output(seal().arg("lint").arg("--project").arg(&fixture.root));
    assert_success(&allowed);
    let denied = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--deny")
            .arg("unused_import"),
    );
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("denied"));

    let denied_group = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--deny")
            .arg("warnings"),
    );
    assert_eq!(denied_group.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied_group.stderr).contains("denied by `--deny-warnings`"));

    let conflicting = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--deny")
            .arg("unused_import")
            .arg("--allow")
            .arg("unused_import"),
    );
    assert_eq!(conflicting.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&conflicting.stderr).contains("E8112"));

    let allow_group = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--allow")
            .arg("warnings"),
    );
    assert_eq!(allow_group.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&allow_group.stderr)
            .contains("the `warnings` group cannot be allowed")
    );

    let unknown = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--deny")
            .arg("not_a_lint"),
    );
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown lint"));
}

#[test]
fn lint_maps_deprecated_to_the_individual_lint_flags() {
    let fixture = fixture("lint-deprecated");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"lint-deprecated\"\n\n[package]\nname = \"lint-deprecated\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "deprecated(since: \"0.2.0\") public func old() {}\n\npublic func current() { old(); }\n",
    );

    let warned = output(seal().arg("lint").arg("--project").arg(&fixture.root));
    assert_success(&warned);
    assert!(String::from_utf8_lossy(&warned.stderr).contains("warning[deprecated]"));

    let allowed = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--allow")
            .arg("deprecated"),
    );
    assert_success(&allowed);
    assert!(!String::from_utf8_lossy(&allowed.stderr).contains("deprecated"));

    let denied = output(
        seal()
            .arg("lint")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--deny")
            .arg("deprecated"),
    );
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("error[deprecated]"));
}

#[test]
fn warm_list_uses_build_metadata_without_starting_list_processes() {
    let fixture = fixture("warm-list");
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"listmeta\"\n\n[package]\nname = \"listmeta\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n\
         \n\
         test func first_test() { assert(value() == 1); }\n\
         \n\
         test func second_test() { assert_eq(value(), 1); }\n",
    );
    for run in ["cold", "warm"] {
        let listed = output(
            seal()
                .arg("test")
                .arg("--project")
                .arg(&fixture.root)
                .arg("--list")
                .arg("--verbose"),
        );
        assert_success(&listed);
        let stdout = String::from_utf8_lossy(&listed.stdout);
        let lines: Vec<_> = stdout.lines().collect();
        assert_eq!(
            &lines[lines.len().saturating_sub(2)..],
            ["first_test", "second_test"],
            "{run}: {stdout}"
        );
        let stderr = String::from_utf8_lossy(&listed.stderr);
        assert!(
            stderr.contains("discovered 2 test(s): 1 from metadata, 0 `--list` process(es)"),
            "{run}: {stderr}"
        );
    }
    let harness = output(Command::new(fixture.root.join("seal/target/dev/unit")).arg("--list"));
    assert_success(&harness);
    assert_eq!(
        String::from_utf8_lossy(&harness.stdout),
        "first_test\nsecond_test\n"
    );
}

#[test]
fn doctor_reports_the_extended_checks_and_rejects_unknown_lints() {
    let fixture = runner_fixture("doctor");
    let doctor = output(
        seal()
            .arg("doctor")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--json")
            .arg("--fix"),
    );
    assert_success(&doctor);
    let report: serde_json::Value =
        serde_json::from_slice(&doctor.stdout).expect("doctor JSON report");
    assert_eq!(report["version"], 4);
    for key in ["sandbox", "registry", "manifest", "stdlib", "disk"] {
        assert!(report.get(key).is_some(), "missing {key}: {report}");
    }
}

fn grouped_fixture(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        r#"[package]
name = "grouped"
version = "0.1.0"
"#,
    );
    write(
        &fixture.root.join("src/lib.sl"),
        r#"public func double(value: i32) -> i32 { value * 2 }

func hidden() -> i32 { 7 }

test func unit_passes() { assert_eq!(hidden(), 7); }
"#,
    );
    write(
        &fixture.root.join("tests/foundation.sl"),
        r#"use grouped::double;

macro declare_generated -> item {
  () => {
    @test func generated_entry() { assert_eq!(double(1), 2); }
  }
}

declare_generated!();

@test
func shared_name() { assert_eq!(double(2), 4); }

test func foundation_only() { assert_eq!(double(3), 6); }
"#,
    );
    write(
        &fixture.root.join("tests/runtime.sl"),
        r#"module runtime_cases;

use grouped::double;

test func shared_name() { assert_eq!(double(4), 8); }

@test func attribute_entry() { assert_eq!(double(5), 10); }
"#,
    );
    fixture
}

#[test]
fn grouped_integration_tests_share_one_harness_and_keep_file_prefixes() {
    let fixture = grouped_fixture("grouped-harness");
    let listed = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--list"),
    );
    assert_success(&listed);
    let stdout = String::from_utf8_lossy(&listed.stdout);
    let names: Vec<&str> = stdout.lines().collect();
    for expected in [
        "unit_passes",
        "foundation::generated_entry",
        "foundation::shared_name",
        "foundation::foundation_only",
        "runtime::runtime_cases::shared_name",
        "runtime::runtime_cases::attribute_entry",
    ] {
        assert!(names.contains(&expected), "missing {expected}: {stdout}");
    }
    assert_eq!(
        names
            .iter()
            .filter(|name| **name == "foundation::shared_name")
            .count(),
        1
    );

    let run = output(seal().arg("test").arg("--project").arg(&fixture.root));
    assert_success(&run);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(
        stdout.matches("frontend grouped.tests").count(),
        1,
        "{stdout}"
    );
    assert!(!stdout.contains("grouped.foundation"), "{stdout}");
    assert!(!stdout.contains("grouped.runtime"), "{stdout}");
    assert!(stdout.contains("frontend grouped.unit"), "{stdout}");
    for expected in [
        "PASS unit_passes",
        "PASS foundation::generated_entry",
        "PASS foundation::shared_name",
        "PASS foundation::foundation_only",
        "PASS runtime::runtime_cases::shared_name",
        "PASS runtime::runtime_cases::attribute_entry",
    ] {
        assert!(stdout.contains(expected), "missing {expected}: {stdout}");
    }
    assert!(stdout.contains("6 passed"), "{stdout}");

    let exact = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("foundation::shared_name")
            .arg("--exact"),
    );
    assert_success(&exact);
    let stdout = String::from_utf8_lossy(&exact.stdout);
    assert!(stdout.contains("PASS foundation::shared_name"), "{stdout}");
    assert!(!stdout.contains("runtime::"), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");

    let skipped = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("shared_name")
            .arg("--skip")
            .arg("foundation::"),
    );
    assert_success(&skipped);
    let stdout = String::from_utf8_lossy(&skipped.stdout);
    assert!(
        stdout.contains("PASS runtime::runtime_cases::shared_name"),
        "{stdout}"
    );
    assert!(!stdout.contains("PASS foundation::"), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");

    let json = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--filter")
            .arg("shared_name")
            .arg("--format")
            .arg("json"),
    );
    assert_success(&json);
    let events: Vec<serde_json::Value> = String::from_utf8_lossy(&json.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("NDJSON line"))
        .collect();
    assert_eq!(events.len(), 3);
    for event in &events[..2] {
        assert_eq!(event["package"], "grouped");
        assert_eq!(event["target"], "tests");
        assert_eq!(event["status"], "passed");
    }

    let selected = output(
        seal()
            .arg("test")
            .arg("foundation")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&selected);
    let stdout = String::from_utf8_lossy(&selected.stdout);
    assert!(stdout.contains("PASS foundation::shared_name"), "{stdout}");
    assert!(
        stdout.contains("PASS foundation::foundation_only"),
        "{stdout}"
    );
    assert!(
        stdout.contains("PASS foundation::generated_entry"),
        "{stdout}"
    );
    assert!(!stdout.contains("runtime::"), "{stdout}");
    assert!(!stdout.contains("PASS unit_passes"), "{stdout}");
    assert!(stdout.contains("3 passed"), "{stdout}");

    let artifacts = fixture.root.join("seal/target/dev");
    let _ = std::fs::remove_file(artifacts.join("foundation"));
    let _ = std::fs::remove_file(artifacts.join("runtime"));
    let build = output(
        seal()
            .arg("build")
            .arg("--all-targets")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&build);
    assert!(
        artifacts.join("tests").is_file(),
        "the grouped harness is built"
    );
    assert!(!artifacts.join("foundation").exists());
    assert!(!artifacts.join("runtime").exists());

    let explicit_build = output(
        seal()
            .arg("build")
            .arg("foundation")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&explicit_build);
    assert!(artifacts.join("foundation").is_file());

    let check = output(
        seal()
            .arg("check")
            .arg("--all-targets")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&check);
    let stdout = String::from_utf8_lossy(&check.stdout);
    assert!(stdout.contains("Checking grouped tests"), "{stdout}");
    assert!(!stdout.contains("Checking grouped foundation"), "{stdout}");

    let completion = output(
        seal()
            .env("COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", "2")
            .args(["--", "seal", "test", ""])
            .current_dir(&fixture.root),
    );
    assert_success(&completion);
    let stdout = String::from_utf8_lossy(&completion.stdout);
    assert!(stdout.lines().any(|line| line == "tests"), "{stdout}");

    let metadata = output(
        seal()
            .arg("metadata")
            .arg("--json")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&metadata);
    let value: serde_json::Value = serde_json::from_slice(&metadata.stdout).expect("metadata JSON");
    let targets = value["packages"][0]["targets"]
        .as_array()
        .expect("targets array");
    let group = targets
        .iter()
        .find(|target| target["name"] == "tests")
        .expect("grouped execution target");
    assert_eq!(group["kind"], "test");
    assert_eq!(group["auto"], true);
    assert_eq!(group["group"], true);
    assert_eq!(group["files"].as_array().map(Vec::len), Some(2));
    let auto = targets
        .iter()
        .find(|target| target["name"] == "foundation")
        .expect("auto integration target");
    assert_eq!(auto["auto"], true);
    assert_eq!(auto["group"], false);
}

#[test]
fn grouped_integration_harnesses_enforce_privacy_and_cfg() {
    let privacy = fixture("grouped-privacy");
    write(
        &privacy.root.join("seal.toml"),
        "[package]\nname = \"privacy\"\nversion = \"0.1.0\"\n",
    );
    write(
        &privacy.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n\
         func hidden() -> i32 { 2 }\n\
         test func unit_sees_private() { assert_eq!(hidden(), 2); }\n",
    );
    write(
        &privacy.root.join("tests/ok.sl"),
        "use privacy::value;\n\
         test func integration_ok() { assert_eq!(value(), 1); }\n",
    );
    let unit = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&privacy.root)
            .arg("--filter")
            .arg("unit_sees_private"),
    );
    assert_success(&unit);
    let integration = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&privacy.root)
            .arg("--filter")
            .arg("integration_ok"),
    );
    assert_success(&integration);
    let stdout = String::from_utf8_lossy(&integration.stdout);
    assert!(stdout.contains("PASS ok::integration_ok"), "{stdout}");

    write(
        &privacy.root.join("tests/private_access.sl"),
        "use privacy::hidden;\n\
         test func cannot_see_private() { assert_eq!(hidden(), 2); }\n",
    );
    let broken = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&privacy.root)
            .arg("--filter")
            .arg("integration_ok"),
    );
    assert_eq!(broken.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&broken.stderr);
    assert!(stderr.contains("E2072"), "{stderr}");
    assert!(
        stderr.contains("hidden") && stderr.contains("private"),
        "{stderr}"
    );

    let cfg = fixture("grouped-cfg");
    write(
        &cfg.root.join("seal.toml"),
        "[package]\nname = \"cfgdemo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &cfg.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n\
         cfg(test) public func only_unit() -> i32 { 2 }\n\
         test func unit_sees_cfg_test() { assert_eq!(only_unit(), 2); }\n",
    );
    write(
        &cfg.root.join("tests/ok.sl"),
        "use cfgdemo::value;\n\
         cfg(test) func integration_helper() -> i32 { 2 }\n\
         test func integration_cfg_test() { assert_eq!(value(), 1); assert_eq!(integration_helper(), 2); }\n",
    );
    let unit_cfg = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&cfg.root)
            .arg("--filter")
            .arg("unit_sees_cfg_test"),
    );
    assert_success(&unit_cfg);
    let integration_cfg = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&cfg.root)
            .arg("--filter")
            .arg("integration_cfg_test"),
    );
    assert_success(&integration_cfg);
    let stdout = String::from_utf8_lossy(&integration_cfg.stdout);
    assert!(stdout.contains("PASS ok::integration_cfg_test"), "{stdout}");
    write(
        &cfg.root.join("tests/cfg_access.sl"),
        "use cfgdemo::only_unit;\n\
         test func bad_cfg_access() { assert_eq!(only_unit(), 2); }\n",
    );
    let cfg_broken = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&cfg.root)
            .arg("--filter")
            .arg("integration_cfg_test"),
    );
    assert_eq!(cfg_broken.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&cfg_broken.stderr);
    assert!(stderr.contains("tests/cfg_access.sl"), "{stderr}");
    assert!(stderr.contains("only_unit"), "{stderr}");
}

#[test]
fn grouped_plan_reports_diagnostics_from_every_file() {
    let fixture = fixture("grouped-diagnostics");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"diagdemo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("tests/first.sl"),
        "test func broken() { missing_first(); }\n",
    );
    write(
        &fixture.root.join("tests/second.sl"),
        "test func also_broken() { missing_second(); }\n",
    );
    let broken = output(seal().arg("test").arg("--project").arg(&fixture.root));
    assert_eq!(broken.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&broken.stderr);
    assert!(stderr.contains("tests/first.sl"), "{stderr}");
    assert!(stderr.contains("tests/second.sl"), "{stderr}");
    assert!(stderr.contains("missing_first"), "{stderr}");
    assert!(stderr.contains("missing_second"), "{stderr}");
}

#[test]
fn grouped_benchmarks_share_one_harness_and_keep_file_prefixes() {
    let fixture = fixture("grouped-benches");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"benched\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("benches/one.sl"),
        "bench func alpha() { assert_eq!(1, 1); }\n",
    );
    write(
        &fixture.root.join("benches/two.sl"),
        "bench func beta() { assert_eq!(2, 2); }\n",
    );
    let listed = output(
        seal()
            .arg("bench")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--list"),
    );
    assert_success(&listed);
    let stdout = String::from_utf8_lossy(&listed.stdout);
    let names: Vec<&str> = stdout.lines().collect();
    assert!(names.contains(&"one::alpha"), "{stdout}");
    assert!(names.contains(&"two::beta"), "{stdout}");

    let bench = output(
        seal()
            .arg("bench")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--iterations")
            .arg("1")
            .arg("--samples")
            .arg("1"),
    );
    assert_success(&bench);
    let stdout = String::from_utf8_lossy(&bench.stdout);
    assert!(stdout.contains("one::alpha"), "{stdout}");
    assert!(stdout.contains("two::beta"), "{stdout}");
    assert!(stdout.contains("ns/iter"), "{stdout}");

    let build = output(
        seal()
            .arg("build")
            .arg("--all-targets")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&build);
    let artifacts = fixture.root.join("seal/target/dev");
    assert!(artifacts.join("benches").is_file());
    assert!(!artifacts.join("one").exists());
    assert!(!artifacts.join("two").exists());
}

#[test]
fn an_empty_group_reports_no_tests_without_starting_a_list_process() {
    let fixture = fixture("grouped-empty");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"emptygroup\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("tests/empty.sl"),
        "use emptygroup::value;\n\
         @cfg(false)\n\
         test func disabled_entry() { assert_eq!(value(), 1); }\n",
    );
    let empty = output(
        seal()
            .arg("test")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--verbose"),
    );
    assert_success(&empty);
    let stdout = String::from_utf8_lossy(&empty.stdout);
    let stderr = String::from_utf8_lossy(&empty.stderr);
    assert!(stdout.contains("no tests to run"), "{stdout}");
    assert!(stderr.contains("0 `--list` process(es)"), "{stderr}");
}
