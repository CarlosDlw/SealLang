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
