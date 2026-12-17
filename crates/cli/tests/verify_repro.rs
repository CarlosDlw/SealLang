//! Determinism and `seal verify-repro` over a macro-heavy project.
//!
//! The fixture is `examples/macros`: it expands to an item, a generated import,
//! and a body expression. Every observation is compared between two fresh
//! copies of the project, so a leak of the build directory or of a map's
//! iteration order shows up as a difference.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/macros")
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "seal-verify-repro-test-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

/// Copies the fixture, excluding generated state.
fn copy_fixture(name: &str) -> PathBuf {
    fn copy(source: &Path, destination: &Path) {
        std::fs::create_dir_all(destination).expect("destination");
        for entry in std::fs::read_dir(source).expect("source") {
            let entry = entry.expect("entry");
            let name = entry.file_name();
            if name == "seal" || name == "target" {
                continue;
            }
            let from = entry.path();
            let to = destination.join(&name);
            if from.is_dir() {
                copy(&from, &to);
            } else {
                std::fs::copy(&from, &to).expect("copy");
            }
        }
    }
    let root = scratch(name);
    copy(&example(), &root);
    root
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn run(root: &Path, arguments: &[&str]) -> Output {
    seal()
        .arg("--project")
        .arg(root)
        .args(arguments)
        .output()
        .expect("the seal binary runs")
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

/// Removes the copy's own path, which necessarily differs between copies.
fn normalized(output: &Output, root: &Path) -> String {
    text(output).replace(&root.to_string_lossy().into_owned(), "<project>")
}

fn marks(text: &str) -> Vec<String> {
    text.split("mark ")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .map(|mark| format!("mark {mark}"))
        .collect()
}

mod determinism {
    use super::*;

    #[test]
    fn two_clean_builds_have_identical_traces() {
        let first = copy_fixture("traces-a");
        let second = copy_fixture("traces-b");
        let left = run(&first, &["expand"]);
        let right = run(&second, &["expand"]);
        assert!(left.status.success(), "stderr: {}", text(&left));
        assert!(right.status.success(), "stderr: {}", text(&right));
        let left = normalized(&left, &first);
        let right = normalized(&right, &second);
        assert!(
            left.contains("rule 0"),
            "the fixture records a rule: {left}"
        );
        assert_eq!(left, right, "two clean builds record the same traces");
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn two_clean_builds_have_identical_marks() {
        let first = copy_fixture("marks-a");
        let second = copy_fixture("marks-b");
        let left = marks(&normalized(&run(&first, &["expand"]), &first));
        let right = marks(&normalized(&run(&second, &["expand"]), &second));
        assert!(!left.is_empty(), "the fixture allocates at least one mark");
        assert_eq!(left, right, "marks do not depend on the build copy");
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn one_and_four_threads_agree() {
        let first = copy_fixture("threads-one");
        let second = copy_fixture("threads-four");
        let one = run(&first, &["build", "-j", "1"]);
        let four = run(&second, &["build", "-j", "4"]);
        assert!(one.status.success(), "stderr: {}", text(&one));
        assert!(four.status.success(), "stderr: {}", text(&four));
        let left = artifacts(&first);
        let right = artifacts(&second);
        assert!(!left.is_empty(), "the build produced an artifact");
        assert_eq!(left, right, "thread count does not reach the output");
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    /// Every file below `seal/target`, keyed by its relative path.
    fn artifacts(root: &Path) -> BTreeMap<String, Vec<u8>> {
        fn collect(root: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(directory).expect("target") {
                let entry = entry.expect("entry");
                let path = entry.path();
                if path.is_dir() {
                    collect(root, &path, files);
                } else if path.is_file() {
                    let name = path
                        .strip_prefix(root)
                        .expect("inside the target")
                        .to_string_lossy()
                        .replace('\\', "/");
                    files.insert(name, std::fs::read(&path).expect("artifact"));
                }
            }
        }
        let mut files = BTreeMap::new();
        collect(root, &root.join("seal/target"), &mut files);
        files
    }

    #[test]
    fn const_generic_builds_are_reproducible_across_copies() {
        fn project(name: &str) -> PathBuf {
            let directory = scratch(name);
            std::fs::create_dir_all(directory.join("src")).expect("directory");
            std::fs::write(
                directory.join("seal.toml"),
                "[project]\nname = \"const-repro\"\nlanguage = \"0.1\"\n\n\
                 [package]\nname = \"const-repro\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
            )
            .expect("manifest");
            std::fs::write(
                directory.join("src/main.sl"),
                "struct Buffer<const N: usize> { data: [u8; N] }\n\
                 impl<const N: usize> Buffer<N> {\n\
                   func len(self: *Buffer<N>) -> usize { N }\n\
                 }\n\
                 public func main() -> i32 {\n\
                   let buffer: Buffer<3> = Buffer { data: [1, 2, 3] };\n\
                   buffer.len() as i32\n\
                 }\n",
            )
            .expect("source");
            directory
        }
        let first = project("const-repro-a");
        let second = project("const-repro-b");
        for root in [&first, &second] {
            let build = run(root, &["build"]);
            assert!(build.status.success(), "stderr: {}", text(&build));
        }
        assert_eq!(
            artifacts(&first),
            artifacts(&second),
            "const generic objects are byte-identical across copies"
        );

        let left = normalized(&run(&first, &["api", "--json"]), &first);
        let right = normalized(&run(&second, &["api", "--json"]), &second);
        assert_eq!(left, right, "const generic API snapshots are deterministic");
        let left = normalized(&run(&first, &["doc", "--json"]), &first);
        let right = normalized(&run(&second, &["doc", "--json"]), &second);
        assert_eq!(left, right, "const generic documentation is deterministic");

        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn reversing_a_hash_map_does_not_change_order() {
        let directory = scratch("order");
        std::fs::create_dir_all(directory.join("src")).expect("directory");
        std::fs::write(
            directory.join("seal.toml"),
            "[project]\nname = \"order\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"order\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
        )
        .expect("manifest");
        std::fs::write(
            directory.join("src/lib.sl"),
            "public macro zeta -> expr { () => 1 }\n\
             public macro alpha -> expr { () => 2 }\n\
             public func middle() -> i32 { 0 }\n",
        )
        .expect("source");
        let output = run(&directory, &["api", "--json"]);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
                .expect("the snapshot is JSON");
        let names: Vec<&str> = parsed["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["name"].as_str().expect("a name"))
            .collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "the snapshot order is the sorted order");
        let _ = std::fs::remove_dir_all(&directory);
    }
}

mod repro {
    use super::*;

    #[test]
    fn the_macro_fixture_is_reproducible() {
        let output = run(&example(), &["verify-repro"]);
        assert!(output.status.success(), "stderr: {}", text(&output));
        assert!(
            text(&output).contains("reproducible"),
            "the command reports the comparison: {}",
            text(&output)
        );
    }

    #[test]
    fn the_fixture_covers_item_and_body_expansion() {
        let output = run(&example(), &["expand"]);
        assert!(output.status.success(), "stderr: {}", text(&output));
        let records = text(&output);
        assert!(
            records.contains("import_helper!"),
            "the item expansion is recorded: {records}"
        );
        assert!(
            records.contains("add_two!") && records.contains("$value (expr)"),
            "the body expansion records its capture: {records}"
        );
    }

    #[test]
    fn the_fixture_covers_generated_imports() {
        let output = run(&example(), &["expand"]);
        assert!(output.status.success(), "stderr: {}", text(&output));
        assert!(
            text(&output).contains("use app :: helper :: doubled"),
            "the generated import is part of the recorded tokens: {}",
            text(&output)
        );
    }
}
