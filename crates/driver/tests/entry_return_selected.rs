//! Command-line acceptance for selected entry points.
//!
//! A project target may name the entry with `entry = "module::function"`. The
//! selected function follows the same exit contract as `main`, its diagnostics
//! point at that function, and every other entry-point rule keeps its own
//! error without a cascading return-type diagnostic.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use seal_plan::{BuildMode, CompilePlan, PlanFile, PlanPackage, PlanProfile};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str, source: &str) -> (Fixture, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "seal-entry-selected-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the fixture root is writable");
    let path = root.join("main.sl");
    std::fs::write(&path, source).expect("the test source is writable");
    (Fixture { root }, path)
}

fn plan(source: &Path, entry: &str, output: Option<PathBuf>) -> CompilePlan {
    CompilePlan {
        version: seal_plan::FORMAT_VERSION,
        target: seal_target::host_triple().as_str().to_owned(),
        profile: PlanProfile::default(),
        mode: BuildMode::Build,
        packages: vec![PlanPackage {
            name: "test".to_owned(),
            version: "0.1.0".to_owned(),
            edition: "2026".to_owned(),
            instance: 0,
            root: source.parent().expect("source parent").to_path_buf(),
            files: vec![PlanFile {
                path: source.to_path_buf(),
                primary: true,
            }],
            exposed: vec!["root".to_owned()],
            dependencies: Vec::new(),
            cfg: seal_plan::CfgOptions::default(),
            prelude: None,
            stdlib: seal_plan::PlanStdlibMode::None,
            harness: None,
        }],
        primary: 0,
        stdlib: None,
        entry: Some(entry.to_owned()),
        metadata: seal_plan::PlanMetadata::default(),
        output,
        target_spec: None,
    }
}

fn write_plan(root: &Path, plan: &CompilePlan) -> PathBuf {
    let path = root.join("plan.json");
    plan.write(&path).expect("the plan writes");
    path
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(arguments)
        .output()
        .expect("the compiler runs")
}

/// Builds the plan and returns the captured compiler output.
fn build(root: &Path, plan: &CompilePlan) -> Output {
    let path = write_plan(root, plan);
    run(&["build", "--plan-file", &path.display().to_string()])
}

#[test]
fn a_selected_entry_with_a_custom_type_runs() {
    let (fixture, source) = fixture(
        "custom",
        r#"module app;

enum Outcome {
  Failure,
  Success,
}

impl EntryReturn for Outcome {
  func into_exit_code(self: Outcome) -> i32 {
    match self {
      Outcome::Failure => 5,
      Outcome::Success => 0,
    }
  }
}

func start() -> Outcome {
  Outcome::Failure
}
"#,
    );
    let binary = fixture.root.join("program");
    let output = build(
        &fixture.root,
        &plan(&source, "app::start", Some(binary.clone())),
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = Command::new(&binary).status().expect("the program runs");
    assert_eq!(status.code(), Some(5), "the selected conversion chose 5");
}

#[test]
fn a_selected_entry_replaces_main_for_the_exit_contract() {
    // `main` returns a type with no conversion, but it is not this target's
    // entry, so it must not decide the status or produce a diagnostic.
    let (fixture, source) = fixture(
        "replaces-main",
        r#"module app;

enum Outcome {
  Failure,
}

impl EntryReturn for Outcome {
  func into_exit_code(self: Outcome) -> i32 {
    6
  }
}

func main() -> bool {
  true
}

func start() -> Outcome {
  Outcome::Failure
}
"#,
    );
    let binary = fixture.root.join("program");
    let output = build(
        &fixture.root,
        &plan(&source, "app::start", Some(binary.clone())),
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = Command::new(&binary).status().expect("the program runs");
    assert_eq!(status.code(), Some(6));
}

#[test]
fn a_selected_entry_that_cannot_convert_points_at_its_own_definition() {
    let (fixture, source) = fixture(
        "selected-invalid",
        r#"module app;

func main() -> i32 {
  9
}

func start() -> bool {
  true
}
"#,
    );
    let output = build(
        &fixture.root,
        &plan(&source, "app::start", Some(fixture.root.join("program"))),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("error[E6001]: invalid entry point"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("--> {}:7:1", source.display())),
        "the span is the selected definition: {stderr}"
    );
    assert!(
        stderr.contains("this entry point returns `bool`"),
        "{stderr}"
    );
}

#[test]
fn a_selected_generic_entry_keeps_the_generic_diagnostic() {
    let (fixture, source) = fixture("generic", "module app;\nfunc start<T>() -> i32 { 0 }\n");
    let output = build(
        &fixture.root,
        &plan(&source, "app::start", Some(fixture.root.join("program"))),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E7003]"), "{stderr}");
    assert!(
        stderr.contains("the entry point cannot be generic, but it declares 1"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("E6001"),
        "a generic entry must not also report a return type: {stderr}"
    );
    assert!(
        !stderr.contains("`main`"),
        "the message names the entry, not a different function: {stderr}"
    );
}

#[test]
fn a_selected_entry_with_parameters_keeps_the_parameters_diagnostic() {
    let (fixture, source) = fixture("parameters", "module app;\nfunc start(value: i32) {}\n");
    let output = build(
        &fixture.root,
        &plan(&source, "app::start", Some(fixture.root.join("program"))),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E6001]"), "{stderr}");
    assert!(
        stderr.contains("the entry point must take no parameters, but it declares 1"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("must return"),
        "the signature error comes before the return contract: {stderr}"
    );
}

#[test]
fn a_selected_entry_that_names_a_value_is_e2087() {
    let (fixture, source) = fixture(
        "value",
        "module app;\nconst VALUE: i32 = 1;\nfunc main() -> i32 { VALUE }\n",
    );
    let output = build(
        &fixture.root,
        &plan(&source, "app::VALUE", Some(fixture.root.join("program"))),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E2087]"), "{stderr}");
    assert!(stderr.contains("does not name a function"), "{stderr}");
    assert!(
        !stderr.contains("E6001"),
        "an unresolved entry must not fall back to `main`: {stderr}"
    );
}
