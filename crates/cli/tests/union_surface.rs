//! A union on the public surface of a package.
//!
//! The API snapshot and the rendered documentation are the two views another
//! package or a tool sees. Both must report a union as a union with named
//! fields and no variants, and a re-export must keep the canonical name of the
//! declaration.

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

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the fixture directory is creatable");
    }
    std::fs::write(path, contents).expect("the fixture file is writable");
}

/// A package whose `shapes` module declares a union and whose root re-exports it.
fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "seal-union-surface-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root.join("seal.toml"),
        "[project]\nname = \"union-surface\"\nlanguage = \"0.1\"\n\n\
         [package]\nname = \"union-surface\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
         description = \"A union on the public surface\"\n\n\
         [package.api]\nexpose = [\"root\", \"shapes\"]\n",
    );
    write(
        &root.join("src/lib.sl"),
        "//! Public union surface.\n\npublic use root::shapes::Value;\n",
    );
    write(
        &root.join("src/shapes.sl"),
        "module shapes;\n\n\
         /// Holds one of two interpretations of the same word.\n\
         public union Value {\n\
           /// The integer interpretation.\n\
           public integer: u32,\n\
           /// The float interpretation.\n\
           public float: f32,\n\
           internal hidden: u8,\n\
         }\n\n\
         impl Copy for Value {}\n\n\
         impl Value {\n\
           /// Reads the integer interpretation.\n\
           public func as_integer(self: *Value) -> u32 {\n\
             unsafe { (*self).integer }\n\
           }\n\
         }\n",
    );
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

fn api_json(fixture: &Fixture) -> serde_json::Value {
    let api = output(
        seal()
            .arg("api")
            .arg("--project")
            .arg(&fixture.root)
            .arg("-p")
            .arg("union-surface")
            .arg("--json"),
    );
    assert_success(&api);
    serde_json::from_slice(&api.stdout).expect("the API snapshot is JSON")
}

/// Returns every item named `name` in `snapshot`.
fn items<'a>(snapshot: &'a serde_json::Value, name: &str) -> Vec<&'a serde_json::Value> {
    snapshot["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter(|item| item["name"] == name)
        .collect()
}

#[test]
fn a_union_and_its_re_export_are_public_items_of_kind_union() {
    let fixture = fixture("kind");
    let snapshot = api_json(&fixture);
    let values = items(&snapshot, "Value");
    assert_eq!(
        values.len(),
        2,
        "the declaration and the re-export: {values:#?}"
    );
    for value in &values {
        assert_eq!(value["kind"], "union");
        assert_eq!(value["visibility"], "public");
    }
    let declaration = values
        .iter()
        .find(|value| value["module"] == "shapes")
        .expect("the declaration lives in `shapes`");
    assert_eq!(declaration["fields"][0]["name"], "float");
    assert_eq!(declaration["fields"][1]["name"], "integer");
    assert_eq!(declaration["layout"]["size"], 4);
    assert_eq!(declaration["layout"]["align"], 4);
    let re_export = values
        .iter()
        .find(|value| value["module"] == "root")
        .expect("the root re-exports the union");
    assert_eq!(re_export["canonical"], "shapes::Value");
    assert_eq!(re_export["fields"][1]["name"], "integer");
}

#[test]
fn the_module_tree_lists_the_declaring_module() {
    let fixture = fixture("modules");
    let snapshot = api_json(&fixture);
    let modules = snapshot["modules"].as_array().expect("modules");
    let paths: Vec<&str> = modules
        .iter()
        .map(|module| module["path"].as_str().expect("a module path"))
        .collect();
    assert_eq!(paths, ["root", "shapes"]);
    assert!(modules.iter().all(|module| module["exposed"] == true));
}

#[test]
fn the_api_snapshot_never_reports_a_union_as_a_struct_or_enum() {
    let fixture = fixture("no-tag");
    let snapshot = api_json(&fixture);
    let values = items(&snapshot, "Value");
    assert!(!values.is_empty());
    for value in &values {
        assert_eq!(value["kind"], "union");
        assert!(
            value.get("variants").is_none(),
            "a union has no variants: {value:#?}"
        );
    }
    let text = serde_json::to_string(&snapshot).expect("JSON");
    assert!(!text.contains("discriminant"), "{text}");
}

#[test]
fn seal_doc_preserves_the_union_kind_and_does_not_invent_variants() {
    let fixture = fixture("doc-json");
    let documentation = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("-p")
            .arg("union-surface")
            .arg("--json"),
    );
    assert_success(&documentation);
    let value: serde_json::Value =
        serde_json::from_slice(&documentation.stdout).expect("the documentation is JSON");
    let shapes = value["modules"]
        .as_array()
        .expect("modules")
        .iter()
        .find(|module| module["path"] == "shapes")
        .expect("the `shapes` module is documented");
    let union = shapes["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["name"] == "Value")
        .expect("the union is documented");
    assert_eq!(union["kind"], "union");
    assert_eq!(
        union["docs"],
        "Holds one of two interpretations of the same word."
    );
    assert_eq!(union["fields"][1]["name"], "integer");
    assert_eq!(union["fields"][1]["ty"], "u32");
    assert!(
        union.get("variants").is_none(),
        "a union is documented without variants: {union:#?}"
    );
}

#[test]
fn the_union_html_page_has_fields_and_no_variant_section() {
    let fixture = fixture("doc-html");
    let directory = fixture.root.join("target/doc");
    let documentation = output(
        seal()
            .arg("doc")
            .arg("--project")
            .arg(&fixture.root)
            .arg("-p")
            .arg("union-surface")
            .arg("-o")
            .arg(&directory),
    );
    assert_success(&documentation);
    let page = std::fs::read_to_string(directory.join("shapes.html")).expect("the module page");
    assert!(page.contains("<span class=\"kind\">union</span>"), "{page}");
    assert!(page.contains("<h3>Fields</h3>"), "{page}");
    assert!(page.contains("The integer interpretation."), "{page}");
    assert!(
        !page.contains("Variants"),
        "a union page has no variant section: {page}"
    );
    assert!(
        !page.contains("hidden"),
        "a private field is not documented: {page}"
    );
}
