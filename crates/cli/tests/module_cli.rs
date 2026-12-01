//! End-to-end coverage for `seal module`.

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
        "seal-module-cli-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temporary root");
    Fixture { root }
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, contents).expect("fixture file");
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("the seal binary runs")
}

fn assert_success(result: &Output) {
    assert!(
        result.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn library(name: &str) -> Fixture {
    let fixture = fixture(name);
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [package.api]\nexpose = [\"root\", \"math\"]\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func answer() -> i32 { 42 }\n",
    );
    write(
        &fixture.root.join("src/math.sl"),
        "module math;\n\npublic func double(value: i32) -> i32 { value * 2 }\n",
    );
    fixture
}

#[test]
fn list_and_show_resolve_modules_and_public_items() {
    let fixture = library("inspect");
    let list = output(
        seal()
            .arg("module")
            .arg("list")
            .arg("--json")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&list);
    let list: serde_json::Value = serde_json::from_slice(&list.stdout).expect("module JSON");
    assert!(
        list["modules"]
            .as_array()
            .expect("modules")
            .iter()
            .any(|module| module["name"] == "math" && module["exposed"] == true)
    );

    let show = output(
        seal()
            .arg("module")
            .arg("show")
            .arg("math")
            .arg("--json")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&show);
    let show: serde_json::Value = serde_json::from_slice(&show.stdout).expect("show JSON");
    assert_eq!(show["package"], "demo");
    assert_eq!(show["files"][0]["public_items"][0]["name"], "double");
}

#[test]
fn new_creates_a_file_and_exposes_it() {
    let fixture = library("new");
    let result = output(
        seal()
            .arg("module")
            .arg("new")
            .arg("app::billing")
            .arg("--public")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&result);
    assert!(fixture.root.join("src/app/billing.sl").is_file());
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(manifest.contains("app::billing"));

    let show = output(
        seal()
            .arg("module")
            .arg("show")
            .arg("app::billing")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&show);
    assert!(String::from_utf8_lossy(&show.stdout).contains("public"));
}

#[test]
fn new_with_test_writes_a_passing_integration_test() {
    let fixture = library("new-test");
    let result = output(
        seal()
            .arg("module")
            .arg("new")
            .arg("app::billing")
            .arg("--public")
            .arg("--test")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&result);
    let test = fixture.root.join("tests/billing.sl");
    assert!(test.is_file());
    let run = output(seal().arg("test").arg("--project").arg(&fixture.root));
    assert_success(&run);
    assert!(String::from_utf8_lossy(&run.stdout).contains("test result: ok"));
}

#[test]
fn new_with_test_requires_a_library() {
    let fixture = fixture("new-test-binary");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/main.sl"),
        "func main() -> i32 { 0 }\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("new")
            .arg("app::billing")
            .arg("--public")
            .arg("--test")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("library"));
    assert!(!fixture.root.join("src/app/billing.sl").exists());
}

#[test]
fn add_registers_an_extra_source_for_an_explicit_target() {
    let fixture = fixture("add");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [targets.app]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/main.sl\"]\n",
    );
    write(
        &fixture.root.join("src/main.sl"),
        "use app::helper::value;\n\nfunc main() -> i32 { value() }\n",
    );
    write(
        &fixture.root.join("lib/helper.sl"),
        "module app::helper;\n\nfunc value() -> i32 { 7 }\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("add")
            .arg("lib/helper.sl")
            .arg("--module")
            .arg("app::helper")
            .arg("--target")
            .arg("app")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&result);
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(manifest.contains("extra-sources"));
    assert!(manifest.contains("lib/helper.sl"));
}

#[test]
fn move_renames_declarations_imports_and_the_public_api() {
    let fixture = fixture("move");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [package.api]\nexpose = [\"app::billing\"]\n",
    );
    write(
        &fixture.root.join("src/app/billing.sl"),
        "module app::billing;\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "use app::billing;\n\npublic func use_billing() {}\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("move")
            .arg("app::billing")
            .arg("app::payments")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&result);
    let declaration =
        std::fs::read_to_string(fixture.root.join("src/app/billing.sl")).expect("declaration");
    assert!(declaration.contains("module app::payments;"));
    let root = std::fs::read_to_string(fixture.root.join("src/lib.sl")).expect("root");
    assert!(root.contains("use app::payments;"));
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(manifest.contains("app::payments"));
    assert!(!manifest.contains("app::billing"));
}

#[test]
fn remove_deletes_a_module_and_its_api_entry() {
    let fixture = library("remove");
    let blocked = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("math")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert!(!blocked.status.success());
    assert!(fixture.root.join("src/math.sl").is_file());

    let dry = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("math")
            .arg("--dry-run")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&dry);
    assert!(
        String::from_utf8_lossy(&dry.stdout).contains("would delete"),
        "stdout: {}",
        String::from_utf8_lossy(&dry.stdout)
    );
    assert!(fixture.root.join("src/math.sl").is_file());

    let removed = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("math")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&removed);
    assert!(!fixture.root.join("src/math.sl").exists());
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(!manifest.contains("math"), "manifest: {manifest}");
    assert!(manifest.contains("root"), "manifest: {manifest}");
}

#[test]
fn remove_refuses_a_module_that_is_still_imported() {
    let fixture = library("remove-imported");
    write(
        &fixture.root.join("src/lib.sl"),
        "use math::double;\n\npublic func answer() -> i32 { double(21) }\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("math")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("still imported"), "stderr: {stderr}");
    assert!(stderr.contains("src/lib.sl"), "stderr: {stderr}");
    assert!(fixture.root.join("src/math.sl").is_file());
}

#[test]
fn remove_keep_files_strips_the_wiring_but_keeps_the_file() {
    let fixture = fixture("remove-keep-files");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [targets.app]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/main.sl\"]\n",
    );
    write(
        &fixture.root.join("src/main.sl"),
        "func main() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("lib/helper.sl"),
        "module app::helper;\n\nfunc value() -> i32 { 7 }\n",
    );
    let added = output(
        seal()
            .arg("module")
            .arg("add")
            .arg("lib/helper.sl")
            .arg("--module")
            .arg("app::helper")
            .arg("--target")
            .arg("app")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&added);

    let removed = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("app::helper")
            .arg("--keep-files")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&removed);
    assert!(fixture.root.join("lib/helper.sl").is_file());
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(!manifest.contains("helper"), "manifest: {manifest}");
    assert!(manifest.contains("src/main.sl"), "manifest: {manifest}");
}

#[test]
fn remove_rolls_back_when_the_public_api_no_longer_resolves() {
    let fixture = fixture("remove-rollback");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [package.api]\nexpose = [\"app\"]\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );
    write(
        &fixture.root.join("src/app/helper.sl"),
        "module app::helper;\n\npublic func value() -> i32 { 7 }\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("remove")
            .arg("app::helper")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("rolled back"), "stderr: {stderr}");
    assert!(stderr.contains("exposes `app`"), "stderr: {stderr}");
    assert!(fixture.root.join("src/app/helper.sl").is_file());
    let manifest = std::fs::read_to_string(fixture.root.join("seal.toml")).expect("manifest");
    assert!(manifest.contains("expose"), "manifest: {manifest}");
}

#[test]
fn check_reports_an_exposed_module_that_does_not_exist() {
    let fixture = fixture("check-missing");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
         [package.api]\nexpose = [\"missing\"]\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "public func answer() -> i32 { 42 }\n",
    );
    let result = output(
        seal()
            .arg("module")
            .arg("check")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stdout).contains("E2081"));
}
