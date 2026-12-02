//! Acceptance tests for the documented project examples.
//!
//! Every example is copied into a temporary directory first, so the repository
//! never collects build artifacts and the examples stay usable as templates.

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
        "seal-acceptance-{}-{}-{name}",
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

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create the destination directory");
    for entry in std::fs::read_dir(from).expect("read the example directory") {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        let destination = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &destination);
        } else {
            std::fs::copy(&path, &destination).expect("copy an example file");
        }
    }
}

fn copy_example(name: &str) -> Fixture {
    let fixture = fixture(name);
    copy_tree(&examples().join(name), &fixture.root);
    fixture
}

#[test]
fn every_project_example_builds_and_runs() {
    for (name, expected) in [
        ("multi-module", 42),
        ("workspace", 42),
        ("type-aliases", 42),
        ("features", 3),
        ("generator", 42),
        ("freestanding", 42),
        ("deprecation", 42),
    ] {
        let fixture = copy_example(name);
        let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
        assert_success(&check);
        let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
        assert_success(&build);
        let run = output(seal().arg("run").arg("--project").arg(&fixture.root));
        assert_eq!(
            run.status.code(),
            Some(expected),
            "{name}: stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_union_example_builds_and_runs_in_a_project() {
    let fixture = fixture("union-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"union-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"union-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The union example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("058_union.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(0),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_try_operator_example_builds_and_runs_in_a_project() {
    let fixture = fixture("try-operator-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"try-operator-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"try-operator-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The postfix propagation example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("060_try_operator.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(0),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_associated_types_example_builds_and_runs_in_a_project() {
    let fixture = fixture("associated-types-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"associated-types-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"associated-types-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The associated types example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("073_associated_types.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(42),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_deref_example_builds_and_runs_in_a_project() {
    let fixture = fixture("deref-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"deref-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"deref-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The deref example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("074_deref.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(42),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_owning_unsizing_example_builds_and_runs_in_a_project() {
    let fixture = fixture("owning-unsizing-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"owning-unsizing-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"owning-unsizing-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The owning unsizing example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("075_owning_unsizing.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(42),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_box_dst_example_builds_and_runs_in_a_project() {
    let fixture = fixture("box-dst-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"box-dst-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"box-dst-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The unsized box example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("076_box_dst.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(42),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_entry_return_example_builds_and_runs_in_a_project() {
    let fixture = fixture("entry-return-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"entry-return-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"entry-return-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The entry-return example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("077_entry_return.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(0),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            run.stderr.is_empty(),
            "release: {release}\nstderr: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_type_alias_example_exposes_canonical_aliases() {
    let fixture = copy_example("type-aliases");
    let api = output(
        seal()
            .arg("api")
            .arg("--project")
            .arg(&fixture.root)
            .arg("-p")
            .arg("geometry")
            .arg("--json"),
    );
    assert_success(&api);
    let snapshot: serde_json::Value = serde_json::from_slice(&api.stdout).expect("api JSON");
    let items = snapshot["items"].as_array().expect("items");
    let point_alias = items
        .iter()
        .find(|item| item["module"] == "root" && item["name"] == "PointAlias")
        .expect("the re-exported alias is listed");
    assert_eq!(point_alias["kind"], "type-alias");
    assert_eq!(point_alias["signature"], "= Point");
    assert_eq!(point_alias["canonical"], "shapes::PointAlias");

    let pair = items
        .iter()
        .find(|item| item["module"] == "root" && item["name"] == "Pair")
        .expect("the generic alias is listed");
    assert_eq!(pair["kind"], "type-alias");
    assert_eq!(pair["signature"], "= (T, T)");
    assert!(pair.get("canonical").is_none());
}

#[test]
fn the_associated_consts_example_builds_and_runs_in_a_project() {
    let fixture = fixture("associated-consts-example");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"associated-consts-example\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"associated-consts-example\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"The associated constants example in a project\"\n",
    )
    .expect("write the manifest");
    std::fs::copy(
        examples().join("082_associated_consts.sl"),
        fixture.root.join("src/main.sl"),
    )
    .expect("copy the example into the project");

    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    for release in [false, true] {
        let mut command = seal();
        command.arg("run").arg("--project").arg(&fixture.root);
        if release {
            command.arg("--release");
        }
        let run = output(&mut command);
        assert_eq!(
            run.status.code(),
            Some(42),
            "release: {release}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

#[test]
fn the_deprecation_example_warns_on_use() {
    let fixture = copy_example("deprecation");
    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let stderr = String::from_utf8_lossy(&check.stderr);
    assert!(
        stderr.contains("warning[deprecated]: `old` is deprecated since 0.1.0"),
        "{stderr}"
    );
    assert!(stderr.contains("this use is deprecated"), "{stderr}");
    assert!(stderr.contains("use current"), "{stderr}");
}

/// Copies one single-file example into a project with the given manifest mode.
fn example_project(name: &str, file: &str, mode: &str) -> Fixture {
    let fixture = fixture(name);
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
             stdlib = \"{mode}\"\n"
        ),
    )
    .expect("write the manifest");
    std::fs::copy(examples().join(file), fixture.root.join("src/main.sl"))
        .expect("copy the example into the project");
    fixture
}

/// Builds and runs a copied example, returning its status and output.
fn build_and_run(fixture: &Fixture, expected: i32) {
    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_success(&check);
    let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
    assert_success(&build);
    let run = output(seal().arg("run").arg("--project").arg(&fixture.root));
    assert_eq!(
        run.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn the_macro_example_builds_and_runs_in_a_project() {
    let fixture = copy_example("macros");
    build_and_run(&fixture, 6);
}

#[test]
fn the_macro_items_example_builds_and_runs_in_a_project() {
    let fixture = example_project("macro-items", "079_macro_items.sl", "std");
    build_and_run(&fixture, 42);
}

#[test]
fn the_macro_hygiene_example_builds_and_runs_in_a_project() {
    let fixture = example_project("macro-hygiene", "080_macro_hygiene.sl", "std");
    build_and_run(&fixture, 46);
}

#[test]
fn a_macro_program_survives_a_rebuild() {
    let fixture = example_project("macro-rebuild", "078_macros.sl", "std");
    for _ in 0..2 {
        let build = output(seal().arg("build").arg("--project").arg(&fixture.root));
        assert_success(&build);
        let run = output(seal().arg("run").arg("--project").arg(&fixture.root));
        assert_eq!(run.status.code(), Some(45));
    }
}

#[test]
fn a_macro_program_is_reproducible() {
    let fixture = copy_example("macros");
    let repro = output(
        seal()
            .arg("--project")
            .arg(&fixture.root)
            .arg("verify-repro"),
    );
    assert_success(&repro);
    assert!(
        String::from_utf8_lossy(&repro.stdout).contains("reproducible"),
        "stdout: {}",
        String::from_utf8_lossy(&repro.stdout)
    );
}

/// A project whose only source is `source`.
fn failing_project(name: &str, source: &str) -> Fixture {
    let fixture = fixture(name);
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n"
        ),
    )
    .expect("write the manifest");
    std::fs::write(fixture.root.join("src/main.sl"), source).expect("write the source");
    fixture
}

#[test]
fn a_macro_error_has_a_stable_exit_code() {
    let fixture = failing_project("macro-error", "func main() -> i32 { missing!() }\n");
    let check = output(seal().arg("check").arg("--project").arg(&fixture.root));
    assert_eq!(check.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&check.stderr).contains("E2220"),
        "stderr: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn a_macro_error_has_a_stable_json_shape() {
    let fixture = failing_project("macro-error-json", "func main() -> i32 { missing!() }\n");
    let check = output(
        seal()
            .arg("check")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--message-format")
            .arg("json"),
    );
    assert_eq!(check.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&check.stdout);
    assert!(stdout.contains("\"code\":\"E2220\""), "stdout: {stdout}");
    assert!(stdout.contains("unknown macro"), "stdout: {stdout}");
}

#[test]
fn a_macro_program_runs_with_no_stdlib() {
    let fixture = example_project("macro-no-stdlib", "080_macro_hygiene.sl", "none");
    build_and_run(&fixture, 46);
}

#[test]
fn a_macro_program_runs_with_core_only() {
    let fixture = fixture("macro-core-only");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"macro-core-only\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"macro-core-only\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         stdlib = \"core\"\n",
    )
    .expect("write the manifest");
    std::fs::write(
        fixture.root.join("src/main.sl"),
        "func main() -> i32 {\n  if matches!(2, 1 | 2) { 0 } else { 1 }\n}\n",
    )
    .expect("write the source");
    build_and_run(&fixture, 0);
}

#[test]
fn the_macro_api_is_listed_in_plan_mode() {
    let fixture = fixture("macro-api");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"macro-api\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"macro-api\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    )
    .expect("write the manifest");
    std::fs::write(
        fixture.root.join("src/lib.sl"),
        "/// Doubles a value.\npublic macro doubled -> expr { ($value:expr) => $value + $value }\n\npublic func value() -> i32 { doubled!(1) }\n",
    )
    .expect("write the source");
    let doc = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--format")
            .arg("json")
            .arg("--json"),
    );
    assert_success(&doc);
    let json = String::from_utf8_lossy(&doc.stdout);
    assert!(json.contains("doubled"), "stdout: {json}");
    assert!(json.contains("macro"), "stdout: {json}");
}

#[test]
fn the_macro_docs_are_generated() {
    let fixture = fixture("macro-docs");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"macro-docs\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"macro-docs\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    )
    .expect("write the manifest");
    std::fs::write(
        fixture.root.join("src/lib.sl"),
        "/// Doubles a value.\npublic macro doubled -> expr { ($value:expr) => $value + $value }\n\npublic func value() -> i32 { doubled!(1) }\n",
    )
    .expect("write the source");
    let doc = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--format")
            .arg("json")
            .arg("--json"),
    );
    assert_success(&doc);
    let json = String::from_utf8_lossy(&doc.stdout);
    assert!(json.contains("\"kind\": \"macro\""), "stdout: {json}");
    assert!(json.contains("doubled"), "stdout: {json}");
}

#[test]
fn the_associated_constant_api_snapshot_and_docs_carry_the_declaration() {
    let fixture = fixture("associated-consts-docs");
    std::fs::create_dir_all(fixture.root.join("src")).expect("create the source directory");
    std::fs::write(
        fixture.root.join("seal.toml"),
        "[project]\nname = \"const-docs\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"const-docs\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    )
    .expect("write the manifest");
    std::fs::write(
        fixture.root.join("src/lib.sl"),
        "/// A bounded value protocol.\n\
         public trait Limit {\n\
         \x20 /// The largest value the protocol accepts.\n\
         \x20 @deprecated(since: \"0.1.0\", replacement: \"Limit::HIGH\")\n\
         \x20 const MAX: i32;\n\n\
         \x20 /// The step between values.\n\
         \x20 const STEP: i32 = 1;\n\n\
         \x20 func boxed(self: *Self) -> i32;\n\
         }\n",
    )
    .expect("write the source");

    let api = output(
        seal()
            .arg("api")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--json"),
    );
    assert_success(&api);
    let snapshot: serde_json::Value = serde_json::from_slice(&api.stdout).expect("api JSON");
    let limit = snapshot["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["name"] == "Limit"))
        .expect("the trait is listed");
    let constants = limit["associated_consts"]
        .as_array()
        .expect("the declarations are listed");
    assert_eq!(constants.len(), 2, "{limit}");
    assert_eq!(constants[0]["name"], "MAX");
    assert_eq!(constants[0]["ty"], "i32");
    assert_eq!(constants[0]["has_default"], false);
    assert_eq!(
        constants[0]["docs"],
        "The largest value the protocol accepts."
    );
    assert_eq!(constants[0]["deprecated"]["since"], "0.1.0");
    assert_eq!(constants[0]["deprecated"]["replacement"], "Limit::HIGH");
    assert_eq!(constants[1]["name"], "STEP");
    assert_eq!(constants[1]["has_default"], true);

    let html = fixture.root.join("docs");
    let doc = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--output")
            .arg(&html)
            .arg("--quiet"),
    );
    assert_success(&doc);
    let page = std::fs::read_to_string(html.join("root.html")).expect("the root page");
    assert!(page.contains("<h3>Associated constants</h3>"), "{page}");
    assert!(
        page.contains(
            "<li><code>MAX</code>: <code>i32</code> <span class=\"badge deprecated\">deprecated since <code>0.1.0</code></span>"
        ),
        "{page}"
    );
    assert!(
        page.contains(
            "<li><code>STEP</code>: <code>i32</code> <span class=\"badge default\">default</span>"
        ),
        "{page}"
    );
    assert!(
        page.contains("<p>The largest value the protocol accepts.</p>"),
        "{page}"
    );

    let json = fixture.root.join("docs-json");
    let doc = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("--format")
            .arg("json")
            .arg("--output")
            .arg(&json)
            .arg("--quiet"),
    );
    assert_success(&doc);
    let document = std::fs::read_to_string(json.join("index.json")).expect("the JSON document");
    assert!(document.contains("\"associated_consts\""), "{document}");
    assert!(document.contains("\"has_default\": false"), "{document}");
    assert!(document.contains("\"has_default\": true"), "{document}");
    assert!(document.contains("Limit::HIGH"), "{document}");
}

#[test]
fn the_spec_docs_cross_check_passes() {
    let grammar = include_str!("../../../docs/spec/grammar.md");
    let statics = include_str!("../../../docs/spec/static-semantics.md");
    let dynamics = include_str!("../../../docs/spec/dynamic-semantics.md");
    let lexical = include_str!("../../../docs/spec/lexical.md");
    for rule in ["**L23.", "**G57.", "**G58.", "**G59.", "**G60.", "**G61."] {
        assert!(
            grammar.contains(rule) || lexical.contains(rule),
            "the specification is missing {rule}"
        );
    }
    for rule in [
        "**S95.", "**S96.", "**S97.", "**S98.", "**S99.", "**S100.", "**S101.", "**S102.",
        "**S103.", "**S104.",
    ] {
        assert!(
            statics.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    assert!(dynamics.contains("**D42."));
}

#[test]
fn the_guide_index_lists_macros() {
    let index = include_str!("../../../docs/language/README.md");
    assert!(index.contains("[`macros.md`](macros.md)"));
    assert!(index.contains("`vec!`"));
}

#[test]
fn the_grammar_snapshot_covers_the_new_surface() {
    let grammar = include_str!("../../../editors/vscode/syntaxes/seal.tmLanguage.json");
    assert!(grammar.contains("macro"));
    let snippets = include_str!("../../../editors/vscode/snippets/seal.json");
    assert!(snippets.contains("Macro definition"));
}

#[test]
fn metadata_and_doctor_describe_a_multi_file_project() {
    let fixture = copy_example("multi-module");
    let metadata = output(seal().arg("metadata").arg("--project").arg(&fixture.root));
    assert_success(&metadata);
    let metadata: serde_json::Value =
        serde_json::from_slice(&metadata.stdout).expect("metadata JSON");
    assert_eq!(metadata["version"], 1);
    assert_eq!(metadata["workspace"]["name"], "multi-module");
    assert_eq!(metadata["packages"][0]["name"], "multi-module");
    let modules = metadata["packages"][0]["modules"]
        .as_array()
        .expect("module list");
    assert!(
        modules.iter().any(|module| module == "app::math")
            && modules.iter().any(|module| module == "app::numbers")
            && modules.iter().any(|module| module == "root"),
        "{metadata}"
    );

    let fix = output(
        seal()
            .arg("doctor")
            .arg("--fix")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&fix);
    let doctor = output(
        seal()
            .arg("doctor")
            .arg("--json")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&doctor);
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor JSON");
    assert!(report["version"].is_number(), "{report}");
    assert!(report["sandbox"].is_object(), "{report}");
}
