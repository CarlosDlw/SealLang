//! End-to-end coverage for the formatting and logging macros.
//!
//! The stdlib suite checks the values a message produces; this file checks what a
//! running program writes to its streams, what the compiler rejects before a
//! program is built, and what a package without a standard library sees.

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
        "seal-cli-format-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("fixture root");
    Fixture { root }
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("the seal binary runs")
}

fn write(path: &Path, contents: &str) {
    std::fs::write(path, contents).expect("fixture source");
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

/// Copies the sources of an example, leaving its build output behind.
///
/// The build directory is the example's own artifact and can be gigabytes, so
/// copying it would make every fixture pay for a build it never reads.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("destination");
    for entry in std::fs::read_dir(from).expect("source directory") {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() && name == "seal" {
            continue;
        }
        let destination = to.join(name);
        if path.is_dir() {
            copy_tree(&path, &destination);
        } else {
            std::fs::copy(&path, &destination).expect("source file");
        }
    }
}

/// Copies the hosted standard-library example and replaces its program.
///
/// The example carries the manifest, the lock file, and the test directory, so a
/// fixture program runs against the real standard library exactly as a user
/// package would.
fn hosted_program(name: &str, source: &str) -> Fixture {
    let fixture = fixture(name);
    copy_tree(&examples().join("stdlib"), &fixture.root);
    write(&fixture.root.join("src/main.sl"), source);
    fixture
}

fn run_program(root: &Path) -> Output {
    output(
        seal()
            .arg("run")
            .arg("--project")
            .arg(root)
            .args(["--quiet"]),
    )
}

fn diagnostics(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Checks the program and reports the rejection, failing when it was accepted.
fn rejected(root: &Path) -> String {
    let checked = output(seal().arg("check").arg("--project").arg(root));
    assert_eq!(
        checked.status.code(),
        Some(1),
        "the program was accepted:\n{}",
        diagnostics(&checked)
    );
    diagnostics(&checked)
}

fn assert_rejected(name: &str, source: &str, expected: &str) -> String {
    let fixture = hosted_program(name, source);
    let reported = rejected(&fixture.root);
    assert!(
        reported.contains(expected),
        "expected `{expected}` for `{source}`:\n{reported}"
    );
    reported
}

#[test]
fn a_unit_variant_formats_through_a_hidden_temporary() {
    let fixture = hosted_program(
        "unit-variant",
        r#"use std::fmt::Developer;
use std::fmt::Error;
use std::fmt::Format;
use std::fmt::Formatter;
use std::fmt::Human;

enum Marker {
  Empty,
}

impl Format<Human> for Marker {
  func fmt(self: *Marker, f: *mut Formatter) -> Result<(), Error> {
    let _ = self;
    f.write_literal("marker")
  }
}

impl Format<Developer> for Marker {
  func fmt(self: *Marker, f: *mut Formatter) -> Result<(), Error> {
    let _ = self;
    f.write_literal("Marker::Empty")
  }
}

func main() -> i32 {
  let human = format!("{}", Marker::Empty);
  let developer = format!("{:?}", Marker::Empty);
  if human.as_str() == "marker" && developer.as_str() == "Marker::Empty" {
    0
  } else {
    1
  }
}
"#,
    );
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
    let output = output(
        seal()
            .arg("run")
            .arg("--project")
            .arg(&fixture.root)
            .args(["--quiet"])
            .env("SEAL_STDLIB", stdlib),
    );
    assert!(
        output.status.success(),
        "a unit variant did not format:\n{}",
        diagnostics(&output)
    );
}

#[test]
fn logging_macros_write_exact_bytes_to_each_stream() {
    let fixture = hosted_program(
        "streams",
        concat!(
            "func main() -> i32 {\n",
            "  print!(\"a\");\n",
            "  println!(\"b\");\n",
            "  eprint!(\"c\");\n",
            "  eprintln!(\"d\");\n",
            "  println!();\n",
            "  eprintln!();\n",
            "  println!(\"{0} {value} {0:#x}\", 255, value = \"v\");\n",
            "  0\n",
            "}\n",
        ),
    );

    let run = run_program(&fixture.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "ab\n\n255 v 0xff\n");
    assert_eq!(String::from_utf8_lossy(&run.stderr), "cd\n\n");
}

#[test]
fn the_format_result_is_one_owned_string() {
    let fixture = hosted_program(
        "owned",
        concat!(
            "use std::string::String;\n",
            "func main() -> i32 {\n",
            "  let text: String = format!(\"{}-{}\", 1, \"two\");\n",
            "  println!(\"{}|{}\", text.as_str(), text.len());\n",
            "  0\n",
            "}\n",
        ),
    );
    let run = run_program(&fixture.root);
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1-two|5\n");
}

#[test]
fn a_formatted_value_is_not_moved_out_of_the_caller() {
    let fixture = hosted_program(
        "borrowed",
        concat!(
            "use std::string::String;\n",
            "use std::vec::Vec;\n",
            "struct Money { cents: i32 }\n",
            "func main() -> i32 {\n",
            "  let text = format!(\"owned\");\n",
            "  let mut numbers: Vec<i32> = Vec::new();\n",
            "  numbers.push(1);\n",
            "  let money = Money { cents: 7 };\n",
            "  println!(\"{} {} {:?} {}\", text, numbers.len(), money.cents, text.as_str());\n",
            "  let again = format!(\"{}|{}\", text.as_str(), numbers.len());\n",
            "  println!(\"{}\", again.as_str());\n",
            "  0\n",
            "}\n",
        ),
    );
    let run = run_program(&fixture.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "owned 1 7 owned\nowned|1\n"
    );
}

#[test]
fn qualified_imported_and_prelude_forms_all_expand() {
    let fixture = hosted_program(
        "forms",
        concat!(
            "use std::fmt::format;\n",
            "use std::fmt::write;\n",
            "use std::io::FixedBuffer;\n",
            "func main() -> i32 {\n",
            "  let mut storage: [u8; 16] = [0u8; 16];\n",
            "  let mut sink = FixedBuffer::new(&mut storage[..]);\n",
            "  println!(\"{}\", format!(\"prelude {} {}\", 1, 2).as_str());\n",
            "  println!(\"{}\", std::fmt::format!(\"qualified {}\", 3).as_str());\n",
            "  println!(\"{}\", format!(\"imported {}\", 4).as_str());\n",
            "  std::fmt::write!(&mut sink, \"{}\", 5).unwrap();\n",
            "  println!(\"{}\", sink.as_str().unwrap());\n",
            "  0\n",
            "}\n",
        ),
    );
    let run = run_program(&fixture.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "prelude 1 2\nqualified 3\nimported 4\n5\n"
    );
}

#[test]
fn a_non_literal_format_is_reported_at_the_argument() {
    let reported = assert_rejected(
        "non_literal",
        concat!(
            "func main() -> i32 {\n",
            "  let pattern: *str = \"{}\";\n",
            "  println!(pattern, 1);\n",
            "  0\n",
            "}\n",
        ),
        "`println!` expects a string literal as its first argument",
    );
    assert!(
        reported.contains("println!(pattern, 1)"),
        "the diagnostic must point at the caller's literal argument:\n{reported}"
    );
}

#[test]
fn malformed_literals_are_rejected_with_their_own_message() {
    let cases = [
        ("unmatched", "println!(\"a}\");", "an unmatched `}`"),
        ("unterminated", "println!(\"a{\");", "an unterminated hole"),
        (
            "nested",
            "println!(\"a{b{c}}\");",
            "cannot contain an unescaped `{`",
        ),
        (
            "presentation",
            "println!(\"{:q}\", 1);",
            "unknown format presentation",
        ),
        (
            "fill",
            "println!(\"{:*8}\", 1);",
            "a fill character requires an alignment",
        ),
        (
            "width",
            "println!(\"{:70000}\", 1);",
            "a format width or precision is too large",
        ),
        (
            "precision",
            "println!(\"{:.x}\", 1);",
            "a format precision needs a decimal number",
        ),
        (
            "selector",
            "println!(\"{a}\", 1);",
            "refers to a missing named argument",
        ),
        (
            "range",
            "println!(\"{3}\", 1);",
            "a format hole refers to a missing positional argument",
        ),
        (
            "mixed",
            "println!(\"{} {0}\", 1);",
            "automatic and explicit positional format arguments cannot be mixed",
        ),
        (
            "unused_positional",
            "println!(\"{}\", 1, 2);",
            "a positional format argument is never used",
        ),
        (
            "unused_named",
            "println!(\"{a}\", a = 1, b = 2);",
            "a named format argument is never used",
        ),
        (
            "duplicate",
            "println!(\"{a}\", a = 1, a = 2);",
            "a named format argument is duplicated",
        ),
        (
            "empty",
            "println!(\"{}\", 1,, 2);",
            "a format argument is empty",
        ),
        (
            "comma",
            "println!(\"{}\" 1);",
            "a format macro expects a comma after its format literal",
        ),
        (
            "first_argument",
            "println!(1);",
            "expects a string literal as its first argument",
        ),
        (
            "sink_required",
            "std::fmt::write!();",
            "expects one expression for `sink`",
        ),
        (
            "sink_comma",
            "let mut storage: [u8; 8] = [0u8; 8];\n  let mut sink = std::io::FixedBuffer::new(&mut storage[..]);\n  std::fmt::write!(sink \"x\");\n",
            "expects a comma after its sink",
        ),
    ];

    for (name, statement, expected) in cases {
        let source = format!("func main() -> i32 {{\n  {statement}\n  0\n}}\n");
        assert_rejected(name, &source, expected);
    }
}

#[test]
fn a_presentation_the_value_cannot_honour_is_a_trait_error_at_the_argument() {
    let reported = assert_rejected(
        "presentation_bound",
        concat!(
            "func main() -> i32 {\n",
            "  println!(\"{:b}\", true);\n",
            "  0\n",
            "}\n",
        ),
        "E3039",
    );
    // The constructor call is generated code, so the diagnostic names the
    // template line that wrote it; the argument is still the type the bound
    // rejects.
    assert!(
        reported.contains("`T: Format<Binary>` is not satisfied by `bool`"),
        "the bound failure names the rejected presentation:\n{reported}"
    );
}

#[test]
fn the_hole_and_literal_limits_are_inclusive() {
    let mut holes = String::new();
    for index in 1..=32 {
        if index > 1 {
            holes.push_str(", ");
        }
        holes.push_str(&index.to_string());
    }
    let message = "{} ".repeat(32);
    let accepted = hosted_program(
        "limit_holes",
        &format!(
            "func main() -> i32 {{\n  println!(\"{}\", {}0);\n  0\n}}\n",
            message, holes
        ),
    );
    let run = run_program(&accepted.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "32 holes must be accepted:\n{}",
        diagnostics(&run)
    );

    let too_many = "{}".repeat(33);
    assert_rejected(
        "limit_holes_33",
        &format!("func main() -> i32 {{\n  println!(\"{too_many}\", 1);\n  0\n}}\n"),
        "too many holes",
    );

    let literal = "x".repeat(16_384);
    let accepted_literal = hosted_program(
        "limit_literal",
        &format!("func main() -> i32 {{\n  println!(\"{literal}\");\n  0\n}}\n"),
    );
    let run = run_program(&accepted_literal.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "a 16384-byte literal must be accepted:\n{}",
        diagnostics(&run)
    );
    assert_eq!(run.stdout.len(), 16_385, "16384 bytes and one newline");

    let oversized = "x".repeat(16_385);
    assert_rejected(
        "limit_literal_16385",
        &format!("func main() -> i32 {{\n  println!(\"{oversized}\");\n  0\n}}\n"),
        "the format literal is too large",
    );
}

#[test]
fn the_argument_limit_is_inclusive() {
    let mut arguments = String::new();
    let mut message = String::new();
    for index in 1..=32 {
        if index > 1 {
            arguments.push_str(", ");
            message.push(' ');
        }
        arguments.push_str(&index.to_string());
        message.push_str("{}");
    }
    let accepted = hosted_program(
        "limit_arguments",
        &format!("func main() -> i32 {{\n  println!(\"{message}\", {arguments});\n  0\n}}\n"),
    );
    let run = run_program(&accepted.root);
    assert_eq!(
        run.status.code(),
        Some(0),
        "32 arguments must be accepted:\n{}",
        diagnostics(&run)
    );

    // The hole limit bounds the argument list: a 33rd argument can never be
    // consumed, so the parser rejects the list before the unused check runs.
    let too_many = format!("{arguments}, 33");
    assert_rejected(
        "limit_arguments_33",
        &format!("func main() -> i32 {{\n  println!(\"{{}}\", {too_many});\n  0\n}}\n"),
        "the format argument list is too large",
    );
}

#[test]
fn a_package_without_a_standard_library_reports_a_missing_macro() {
    let root = fixture("no_stdlib");
    std::fs::create_dir_all(root.root.join("src")).expect("source directory");
    write(
        &root.root.join("seal.toml"),
        concat!(
            "[project]\n",
            "name = \"bare\"\n",
            "language = \"0.1\"\n",
            "\n",
            "[package]\n",
            "name = \"bare\"\n",
            "version = \"0.1.0\"\n",
            "stdlib = \"none\"\n",
        ),
    );
    write(
        &root.root.join("src/main.sl"),
        "func main() -> i32 {\n  println!(\"{}\", 1);\n  0\n}\n",
    );

    let reported = rejected(&root.root);
    assert!(
        reported.contains("E2220"),
        "a package without a standard library reports an unknown macro:\n{reported}"
    );
    assert!(
        !reported.contains("panicked") && !reported.contains("internal"),
        "the diagnostic must be a caller error:\n{reported}"
    );
}
