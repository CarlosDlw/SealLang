//! The S11g exit slice: a generated item is indistinguishable from source.
//!
//! The `record!` fixture builds a struct, an `impl`, and a function from the
//! standard library's authoring surface. The hand-written fixture writes the
//! same public surface directly. The tests compare the API snapshot, the HIR
//! shape (in the driver's unit tests), and the running behavior.

mod support;

use std::path::Path;
use std::process::Command;

use support::SourceFile;

/// The generated fixture and its hand-written counterpart.
const RECORD_MACRO: &str = include_str!("fixtures/record_macro.sl");
const RECORD_HANDWRITTEN: &str = include_str!("fixtures/record_handwritten.sl");

/// Compiles `source`, runs the program, and returns its exit status.
fn run(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary)
        .output()
        .expect("the built program runs");
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

/// Drops the identity fields that differ between two fixture file names.
fn without_package_identity(mut snapshot: seal_api::ApiSnapshot) -> seal_api::ApiSnapshot {
    snapshot.package = "fixture".to_owned();
    snapshot.package_version.clear();
    snapshot
}

mod equivalence {
    use super::*;

    #[test]
    fn a_built_struct_matches_the_hand_written_one() {
        let generated = SourceFile::new("record-built-struct", RECORD_MACRO).api();
        let hand_written = SourceFile::new("record-source-struct", RECORD_HANDWRITTEN).api();
        let generated = generated
            .items
            .iter()
            .find(|item| item.name == "Record")
            .expect("the generated struct is public");
        let hand_written = hand_written
            .items
            .iter()
            .find(|item| item.name == "Record")
            .expect("the hand-written struct is public");
        assert_eq!(generated.kind, hand_written.kind);
        assert_eq!(generated.visibility, hand_written.visibility);
        assert_eq!(generated.fields, hand_written.fields);
    }

    #[test]
    fn a_record_macro_generates_struct_impl_and_function() {
        assert_eq!(run("record-generated", RECORD_MACRO), 7);
        assert_eq!(run("record-hand-written", RECORD_HANDWRITTEN), 7);
    }

    #[test]
    fn a_generated_item_joins_the_api_like_a_source_item() {
        let generated =
            without_package_identity(SourceFile::new("record-api-generated", RECORD_MACRO).api());
        let hand_written = without_package_identity(
            SourceFile::new("record-api-source", RECORD_HANDWRITTEN).api(),
        );
        assert_eq!(
            generated.modules, hand_written.modules,
            "the generated declarations join the same module"
        );
        assert_eq!(
            generated.items, hand_written.items,
            "the generated public surface matches the source surface"
        );
        assert_eq!(
            generated.items.len(),
            2,
            "the struct and the factory are public; the methods belong to the impl"
        );
    }
}

mod docs {
    #[test]
    fn attributes_md_describes_item_modes() {
        let attributes = include_str!("../../../docs/language/attributes.md");
        assert!(attributes.contains("| `Item` |"));
        assert!(attributes.contains("| `Items` |"));
        assert!(attributes.contains("exactly one declaration"));
        assert!(attributes.contains("zero or more declarations"));
    }

    #[test]
    fn attributes_md_describes_views_and_builders() {
        let attributes = include_str!("../../../docs/language/attributes.md");
        assert!(attributes.contains("`Decl::from_tokens`"));
        assert!(attributes.contains("`Decl::to_tokens`"));
        assert!(attributes.contains("StructBuilder"));
        assert!(attributes.contains("BuildError"));
    }

    #[test]
    fn macros_md_names_the_shared_fixed_point() {
        let macros = include_str!("../../../docs/language/macros.md");
        assert!(macros.contains("Both engines"));
        assert!(macros.contains("fixed point"));
    }
}

mod digest {
    use super::*;

    #[test]
    fn the_stdlib_digest_matches() {
        let descriptor = include_str!("../../../stdlib/stdlib.toml");
        let expected = descriptor
            .lines()
            .find_map(|line| line.strip_prefix("digest = \""))
            .and_then(|line| line.strip_suffix('"'))
            .expect("the descriptor names a digest");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
        let stdlib = seal_stdlib::Stdlib::load_from(&root)
            .expect("the descriptor digest matches the shipped standard library");
        assert_eq!(stdlib.digest(), expected);
    }
}
