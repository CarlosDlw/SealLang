//! Cache and replay behavior for macro projects.
//!
//! A second run must report exactly what a clean run reports, removing a macro
//! must remove its records, and a cycle must be reported every time. The
//! comparison is between two invocations of the real binary, so the on-disk
//! cache and the session cache both participate.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn project_files(name: &str, file: &str, source: &str) -> Project {
    let root = std::env::temp_dir().join(format!(
        "seal-cache-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("the project directory is writable");
    std::fs::write(
        root.join("seal.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n"
        ),
    )
    .expect("the manifest is writable");
    std::fs::write(root.join(file), source).expect("the source is writable");
    Project(root)
}

fn project(name: &str, source: &str) -> Project {
    project_files(name, "src/lib.sl", source)
}

fn binary_project(name: &str, source: &str) -> Project {
    project_files(name, "src/main.sl", source)
}

impl Project {
    fn write(&self, source: &str) {
        std::fs::write(self.0.join("src/lib.sl"), source).expect("the source is writable");
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_seal"));
        command
            .arg("--project")
            .arg(&self.0)
            .args(arguments)
            .env_remove("SEAL_MACRO_CACHE_DIR");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments)
            .output()
            .expect("the seal binary runs")
    }

    fn run_with_cache_env(&self, arguments: &[&str], value: impl AsRef<std::ffi::OsStr>) -> Output {
        let mut command = self.command(arguments);
        command.env("SEAL_MACRO_CACHE_DIR", value);
        command.output().expect("the seal binary runs")
    }

    /// Copies the source, keeping the package name so output stays comparable.
    fn copy(&self, name: &str) -> Project {
        let copy = project(name, "");
        std::fs::copy(self.0.join("seal.toml"), copy.0.join("seal.toml"))
            .expect("the manifest copy");
        std::fs::copy(self.0.join("src/lib.sl"), copy.0.join("src/lib.sl"))
            .expect("the source copy");
        copy
    }
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

/// Replaces each project's own path so two copies are comparable.
fn normalized(output: &Output, project: &Project) -> String {
    text(output).replace(&project.0.to_string_lossy().into_owned(), "<project>")
}

const TWICE: &str = "internal macro twice -> expr { ($value:expr) => $value + $value }\n\n\
                     public func value() -> i32 { twice!(1) }\n";

const FAILING: &str = "internal macro twice -> expr { ($value:expr) => $value + $value }\n\n\
                       public func value() -> i32 { twice!(true) }\n";

const SUPERMACRO: &str = "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n\
                         let _ = input.tokens().len();\n\
                         Outcome::Ok(Expansion::of(quote_text(\"42\")))\n\
                         }\n\
                         public func main() -> i32 {\n\
                         answer!() as i32\n\
                         }\n";

fn cache_entries_at(directory: &std::path::Path) -> usize {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .count()
        })
        .unwrap_or(0)
}

fn cache_entries(project: &Project) -> usize {
    cache_entries_at(&project.0.join("seal/cache/expand"))
}

#[test]
fn a_cached_run_and_a_clean_run_report_the_same_diagnostics() {
    let project = project("diagnostics-cached", FAILING);
    let first = project.run(&["check"]);
    let second = project.run(&["check"]);
    assert!(!first.status.success(), "the fixture has an error");
    let clean_project = project.copy("diagnostics-clean");
    let clean = clean_project.run(&["check"]);
    assert_eq!(
        normalized(&second, &project),
        normalized(&clean, &clean_project),
        "a repeated run reports what a clean run reports"
    );
}

#[test]
fn a_cached_run_and_a_clean_run_have_the_same_traces() {
    let project = project("traces-cached", TWICE);
    let first = project.run(&["expand"]);
    let second = project.run(&["expand"]);
    assert!(first.status.success(), "stderr: {}", text(&first));
    assert_eq!(normalized(&first, &project), normalized(&second, &project));
    let clean = project.copy("traces-clean");
    let clean_output = clean.run(&["expand"]);
    assert_eq!(
        normalized(&second, &project),
        normalized(&clean_output, &clean),
        "a repeated run prints the traces a clean run prints"
    );
}

#[test]
fn removing_a_macro_removes_its_records() {
    let project = project("removal", TWICE);
    let before = project.run(&["expand"]);
    assert!(
        text(&before).contains("twice!"),
        "stderr: {}",
        text(&before)
    );

    project.write("public func value() -> i32 { 1 }\n");
    let after = project.run(&["expand"]);
    assert!(after.status.success(), "stderr: {}", text(&after));
    assert!(
        !text(&after).contains("twice!"),
        "the removed macro leaves no record: {}",
        text(&after)
    );
}

#[test]
fn adding_a_macro_records_it_once() {
    let project = project("addition", "public func value() -> i32 { 1 }\n");
    let before = project.run(&["expand"]);
    assert!(before.status.success(), "stderr: {}", text(&before));
    assert!(!text(&before).contains("twice!"));

    project.write(TWICE);
    let after = project.run(&["expand"]);
    assert!(after.status.success(), "stderr: {}", text(&after));
    assert_eq!(
        text(&after).matches("twice!").count(),
        1,
        "one call produces one record: {}",
        text(&after)
    );
}

#[test]
fn a_generated_macro_round_is_replayed() {
    let source = "macro outer -> item {\n  () => {\n    \
                  macro `inner` -> expr { () => 7 }\n  }\n}\n\n\
                  outer!();\n\npublic func value() -> i32 { inner!() }\n";
    let project = project("generated-round", source);
    let first = project.run(&["expand"]);
    let second = project.run(&["expand"]);
    assert!(first.status.success(), "stderr: {}", text(&first));
    assert!(
        text(&first).contains("inner!"),
        "the generated macro round is recorded: {}",
        text(&first)
    );
    assert_eq!(normalized(&first, &project), normalized(&second, &project));
}

#[test]
fn a_cycle_is_reported_on_every_run() {
    let source = "macro looping -> expr { () => looping!() }\n\n\
                  public func value() -> i32 { looping!() }\n";
    let project = project("cycle", source);
    let first = project.run(&["check"]);
    let second = project.run(&["check"]);
    assert!(!first.status.success(), "the cycle is an error");
    assert_eq!(
        normalized(&first, &project),
        normalized(&second, &project),
        "the cycle is reported identically on every run"
    );
}

#[test]
fn no_stale_generated_unit_survives() {
    let source = "macro emit -> item {\n  () => {\n    \
                  public func `generated`() -> i32 { 1 }\n  }\n}\n\n\
                  emit!();\n\npublic func value() -> i32 { generated() }\n";
    let project = project("stale", source);
    let before = project.run(&["check"]);
    assert!(before.status.success(), "stderr: {}", text(&before));

    // Keep the use, drop the call: the generated unit must not linger.
    project.write(
        "macro emit -> item {\n  () => {\n    \
         public func `generated`() -> i32 { 1 }\n  }\n}\n\n\
         public func value() -> i32 { generated() }\n",
    );
    let after = project.run(&["check"]);
    assert!(!after.status.success(), "the generated item is gone");
    assert!(
        text(&after).contains("generated"),
        "the error names the missing generated item: {}",
        text(&after)
    );
}

#[test]
fn all_project_commands_fill_the_project_macro_cache() {
    let cases: [(&str, &[&str]); 4] = [
        ("build", &["build"]),
        (
            "check",
            &[
                "check",
                "--message-format=json",
                "--color=never",
                "--quiet",
                "--check-codegen",
            ],
        ),
        ("expand", &["expand"]),
        ("run", &["run"]),
    ];
    for (name, arguments) in cases {
        let project = binary_project(&format!("project-cache-{name}"), SUPERMACRO);
        let output = project.run(arguments);
        if name == "run" {
            assert_eq!(output.status.code(), Some(42), "{name}: {}", text(&output));
        } else {
            assert!(output.status.success(), "{name}: {}", text(&output));
        }
        assert!(
            cache_entries(&project) > 0,
            "`seal {name}` writes the project expansion cache"
        );
    }
}

#[test]
fn a_target_pointer_width_change_invalidates_the_persistent_frontend_cache() {
    let source = "struct Buffer<const N: usize> { marker: u8 }\n\
                  func main() { let _b: Buffer<5000000000> = Buffer { marker: 0 }; }\n";
    let project = binary_project("target-width-cache", source);
    let first = project.run(&["check"]);
    assert!(first.status.success(), "stderr: {}", text(&first));

    let host = seal_target::host_triple();
    let spec_path = project
        .0
        .join("seal")
        .join("targets")
        .join(format!("{host}.toml"));
    std::fs::create_dir_all(spec_path.parent().expect("the spec directory exists"))
        .expect("the target directory is writable");
    std::fs::write(
        &spec_path,
        format!("triple = \"{host}\"\npointer-width = 32\n"),
    )
    .expect("the target specification is writable");

    let narrow = project.run(&["check"]);
    assert!(
        !narrow.status.success(),
        "a 32-bit target rejects the value"
    );
    assert!(
        text(&narrow).contains("E3155"),
        "the narrow target reports the const range error: {}",
        text(&narrow)
    );

    std::fs::remove_file(&spec_path).expect("the target specification is removed");
    let restored = project.run(&["check"]);
    assert!(
        restored.status.success(),
        "the 64-bit target accepts the cached value again: {}",
        text(&restored)
    );
}

#[test]
fn a_const_initializer_change_rebuilds_the_run_output() {
    let source = "const LEN: usize = 2;\npublic func main() -> i32 { LEN as i32 }\n";
    let project = binary_project("const-cache-run", source);
    let first = project.run(&["run"]);
    assert_eq!(first.status.code(), Some(2), "stderr: {}", text(&first));

    std::fs::write(
        project.0.join("src/main.sl"),
        "const LEN: usize = 3;\npublic func main() -> i32 { LEN as i32 }\n",
    )
    .expect("the source is writable");
    let second = project.run(&["run"]);
    assert_eq!(second.status.code(), Some(3), "stderr: {}", text(&second));
}

#[test]
fn the_cache_environment_overrides_and_can_disable_the_project_cache() {
    let project = binary_project("cache-override-check", SUPERMACRO);
    let custom = project.0.join("custom-expand");
    let output = project.run_with_cache_env(&["check", "--check-codegen"], custom.as_os_str());
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        cache_entries_at(&custom) > 0,
        "the override directory receives entries"
    );
    assert_eq!(
        cache_entries(&project),
        0,
        "the project directory stays unused when the environment names another one"
    );

    let build = binary_project("cache-override-build", SUPERMACRO);
    let custom_build = build.0.join("custom-expand");
    let output = build.run_with_cache_env(&["build"], custom_build.as_os_str());
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        cache_entries_at(&custom_build) > 0,
        "the build uses the override directory"
    );
    assert_eq!(cache_entries(&build), 0);

    let disabled = binary_project("cache-disabled-check", SUPERMACRO);
    let output = disabled.run_with_cache_env(&["expand"], "off");
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(cache_entries(&disabled), 0, "`off` disables the cache");

    let disabled_build = binary_project("cache-disabled-build", SUPERMACRO);
    let output = disabled_build.run_with_cache_env(&["build"], "off");
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(cache_entries(&disabled_build), 0);
}

/// Returns the parsed worker state of a project that has used the worker.
fn worker_state(project: &Project) -> serde_json::Value {
    let root = project.0.join("seal/worker");
    let mut states: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("the worker directory exists")
        .flatten()
        .map(|entry| entry.path().join("server.json"))
        .filter(|path| path.is_file())
        .collect();
    states.sort();
    assert_eq!(states.len(), 1, "one worker state per environment key");
    serde_json::from_slice(&std::fs::read(&states[0]).expect("the state file reads"))
        .expect("the worker state is JSON")
}

#[test]
fn one_shot_commands_reuse_the_project_worker_and_clean_removes_it() {
    let project = binary_project("worker-reuse", "func main() -> i32 { 7 }\n");
    let no_cache = project.run(&["check", "--no-cache"]);
    assert!(no_cache.status.success(), "{}", text(&no_cache));
    assert!(
        !project.0.join("seal/worker").exists(),
        "a cache-bypassing command runs the compiler in-process"
    );

    let first = project.run(&["check"]);
    assert!(first.status.success(), "{}", text(&first));
    let first_state = worker_state(&project);

    std::fs::write(project.0.join("src/main.sl"), "func main() -> i32 { 8 }\n")
        .expect("the source is writable");
    let checked = project.run(&["check"]);
    assert!(checked.status.success(), "{}", text(&checked));
    let edited_state = worker_state(&project);
    assert_eq!(
        edited_state["pid"], first_state["pid"],
        "an edit keeps the same worker process"
    );
    assert_eq!(edited_state["token"], first_state["token"]);

    let run = project.run(&["run"]);
    assert_eq!(run.status.code(), Some(8), "{}", text(&run));
    let run_state = worker_state(&project);
    assert_eq!(run_state["pid"], first_state["pid"]);

    let cached_run = project.run(&["--verbose", "run"]);
    assert_eq!(cached_run.status.code(), Some(8), "{}", text(&cached_run));
    assert!(
        text(&cached_run).contains("cache hit"),
        "an unchanged run reuses the cached executable: {}",
        text(&cached_run)
    );

    let clean = project.run(&["clean"]);
    assert!(clean.status.success(), "{}", text(&clean));
    assert!(
        !project.0.join("seal/worker").exists(),
        "clean removes the worker state and stops the worker"
    );
}
