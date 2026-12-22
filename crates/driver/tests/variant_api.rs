//! The public API snapshot of a variant alias.
//!
//! A public `use Enum::Variant` is an alias, not a second definition. The
//! snapshot must still expose it under its public name with the variant kind,
//! the enum signature, and the canonical variant target.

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
            "seal-variant-api-{}-{}-{name}",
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

#[test]
fn a_public_variant_alias_is_listed_with_its_enum_signature_and_target() {
    let snapshot = Snapshot::new(
        "alias",
        "public use root::Option::Some as Present;\n\
         /// A choice between a value and its absence.\n\
         public enum Option {\n\
           /// The present value.\n\
           deprecated(since: \"0.2.0\", note: \"prefer the qualified spelling\")\n\
           Some(i32),\n\
           None,\n\
         }\n\
         func main() {}\n",
    )
    .write();

    let items = snapshot["items"].as_array().expect("items");
    let matches: Vec<&serde_json::Value> = items
        .iter()
        .filter(|item| item["name"] == "Present")
        .collect();
    assert_eq!(matches.len(), 1, "the alias appears once: {items:#?}");
    let alias = matches[0];
    assert_eq!(alias["kind"], "variant");
    assert_eq!(alias["module"], "root");
    assert_eq!(alias["canonical"], "root::Some");
    assert_eq!(alias["signature"], "Option::Some");
    assert_eq!(alias["visibility"], "public");
    assert_eq!(alias["docs"], "The present value.");
    assert_eq!(alias["deprecated"]["since"], "0.2.0");
    assert_eq!(alias["deprecated"]["note"], "prefer the qualified spelling");
    assert!(alias["fields"].is_null());
    assert!(alias["variants"].is_null());
}

#[test]
fn variants_with_the_same_name_in_distinct_enums_do_not_collide() {
    let snapshot = Snapshot::new(
        "collision",
        "public use root::Value::Unknown as ValueUnknown;\n\
         public enum Value { Unknown(u32), Known(i32) }\n\
         public enum Opcode { Unknown(u32), Known(i32) }\n\
         func main() {}\n",
    )
    .write();

    let items = snapshot["items"].as_array().expect("items");
    let variant_items: Vec<&serde_json::Value> = items
        .iter()
        .filter(|item| item["kind"] == "variant")
        .collect();
    assert_eq!(
        variant_items.len(),
        1,
        "only the alias is a standalone variant item: {items:#?}"
    );
    assert_eq!(variant_items[0]["name"], "ValueUnknown");
    assert_eq!(variant_items[0]["canonical"], "root::Unknown");

    let enums: Vec<&serde_json::Value> =
        items.iter().filter(|item| item["kind"] == "enum").collect();
    assert_eq!(enums.len(), 2, "both enums are present: {items:#?}");
    for item in enums {
        let variants: Vec<&str> = item["variants"]
            .as_array()
            .expect("variants")
            .iter()
            .map(|variant| variant["name"].as_str().expect("a variant name"))
            .collect();
        assert_eq!(variants, ["Known", "Unknown"]);
    }
}
