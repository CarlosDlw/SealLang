//! The public API snapshot of a union.
//!
//! `--emit=api` is the document `seal api`, `seal doc`, the registry, and the
//! compatibility checker consume, so a union must appear in it with its own
//! kind, public fields, layout, and implementations. Each test pins one part of
//! that contract.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_FILE: AtomicU32 = AtomicU32::new(0);

/// A source file and the snapshot written from it, removed on drop.
struct Snapshot {
    source: PathBuf,
    output: PathBuf,
}

impl Snapshot {
    fn new(name: &str, source: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "seal-union-api-{}-{}-{name}",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        let source_path = base.with_extension("sl");
        std::fs::write(&source_path, source).expect("the test source is writable");
        Self {
            source: source_path,
            output: base.with_extension("api.json"),
        }
    }

    /// Compiles the source with `--emit=api` and returns the parsed snapshot.
    fn write(&self) -> serde_json::Value {
        let status = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg("--emit=api")
            .arg("-o")
            .arg(&self.output)
            .arg(&self.source)
            .status()
            .expect("the compiler runs");
        assert!(status.success(), "the snapshot build failed: {status}");
        let text = std::fs::read_to_string(&self.output).expect("the snapshot is written");
        serde_json::from_str(&text).expect("the snapshot is JSON")
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.source);
        let _ = std::fs::remove_file(&self.output);
    }
}

/// Returns the only item named `name` in `snapshot`.
fn item<'a>(snapshot: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    let items = snapshot["items"].as_array().expect("items");
    let matches: Vec<&serde_json::Value> =
        items.iter().filter(|item| item["name"] == name).collect();
    assert_eq!(
        matches.len(),
        1,
        "expected one item named {name}: {items:#?}"
    );
    matches[0]
}

/// Returns the sorted field names of `item`.
fn field_names(item: &serde_json::Value) -> Vec<&str> {
    item["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|field| field["name"].as_str().expect("a named field"))
        .collect()
}

#[test]
fn a_union_is_listed_with_its_kind_fields_docs_and_layout() {
    let snapshot = Snapshot::new(
        "kind",
        "/// Holds one of two interpretations of the same word.\n\
         public union Value {\n\
           /// The integer interpretation.\n\
           public integer: u32,\n\
           /// The float interpretation.\n\
           public float: f32,\n\
           internal hidden: u8,\n\
         }\n\n\
         func main() {}\n",
    )
    .write();
    let value = item(&snapshot, "Value");
    assert_eq!(value["kind"], "union");
    assert_eq!(value["module"], "root");
    assert_eq!(value["visibility"], "public");
    assert_eq!(
        value["docs"],
        "Holds one of two interpretations of the same word."
    );
    // A private field is not part of the callable surface; it shows up through
    // the layout, which covers every field.
    assert_eq!(field_names(value), ["float", "integer"]);
    assert_eq!(value["fields"][0]["ty"], "f32");
    assert_eq!(value["fields"][0]["visibility"], "public");
    assert_eq!(value["fields"][0]["docs"], "The float interpretation.");
    assert_eq!(value["layout"]["size"], 4);
    assert_eq!(value["layout"]["align"], 4);
}

#[test]
fn a_union_snapshot_has_no_variants_and_no_discriminant() {
    let snapshot = Snapshot::new(
        "variants",
        "public union Value {\n\
           public integer: u32,\n\
           public float: f32,\n\
         }\n\n\
         func main() {}\n",
    )
    .write();
    let value = item(&snapshot, "Value");
    assert!(
        value.get("variants").is_none(),
        "a union has no variants: {value:#?}"
    );
    let text = serde_json::to_string(&snapshot).expect("JSON");
    assert!(
        !text.contains("discriminant") && !text.contains("variant"),
        "a union snapshot invents a tag: {text}"
    );
}

#[test]
fn a_union_lists_its_implementations() {
    let snapshot = Snapshot::new(
        "implementations",
        "public union Value {\n\
           public integer: u32,\n\
         }\n\n\
         impl Copy for Value {}\n\n\
         impl Value {\n\
           /// Reads the integer interpretation.\n\
           public func as_integer(self: *Value) -> u32 {\n\
             unsafe { (*self).integer }\n\
           }\n\
         }\n\n\
         func main() {}\n",
    )
    .write();
    let value = item(&snapshot, "Value");
    let implementations = value["implementations"]
        .as_array()
        .expect("implementations");
    let methods: Vec<&str> = implementations
        .iter()
        .flat_map(|implementation| {
            implementation["methods"]
                .as_array()
                .expect("methods")
                .iter()
                .map(|method| method.as_str().expect("a method name"))
        })
        .collect();
    assert!(methods.contains(&"as_integer"), "{implementations:#?}");
    let traits: Vec<&str> = implementations
        .iter()
        .filter_map(|implementation| implementation["trait"].as_str())
        .collect();
    assert!(traits.contains(&"Copy"), "{implementations:#?}");
}

#[test]
fn a_generic_union_has_no_single_layout() {
    let snapshot = Snapshot::new(
        "generic",
        "public union Slot<T: Copy> {\n\
           public value: T,\n\
           public flag: u8,\n\
         }\n\n\
         func main() {}\n",
    )
    .write();
    let slot = item(&snapshot, "Slot");
    assert_eq!(slot["kind"], "union");
    assert_eq!(field_names(slot), ["flag", "value"]);
    assert_eq!(slot["fields"][0]["ty"], "u8");
    assert_eq!(slot["fields"][1]["ty"], "T");
    // One layout per instantiation; the snapshot has no type environment in
    // which to choose one, exactly like a generic struct.
    assert!(
        slot.get("layout").is_none(),
        "a generic union reports no layout: {slot:#?}"
    );
}

#[test]
fn a_deprecated_union_keeps_its_deprecation() {
    let snapshot = Snapshot::new(
        "deprecated",
        "deprecated(\n\
           since: \"0.1.0\",\n\
           note: \"the current representation replaces it\",\n\
           replacement: \"Word\",\n\
         )\n\
         public union Value {\n\
           public integer: u32,\n\
         }\n\n\
         func main() {}\n",
    )
    .write();
    let value = item(&snapshot, "Value");
    assert_eq!(value["kind"], "union");
    assert_eq!(value["deprecated"]["since"], "0.1.0");
    assert_eq!(
        value["deprecated"]["note"],
        "the current representation replaces it"
    );
    assert_eq!(value["deprecated"]["replacement"], "Word");
}
