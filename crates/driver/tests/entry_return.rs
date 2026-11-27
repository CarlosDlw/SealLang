//! Command-line acceptance for the entry exit contract.
//!
//! Every test builds a real program and observes the process status, so the
//! conversion is exercised exactly as the linker and the operating system see
//! it. The library mode is part of the contract: `i32`, `()` and a custom
//! implementation work with no library at all, while `Result` needs `core`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A temporary source file and the executable built from it.
struct Program {
    source: PathBuf,
    binary: PathBuf,
}

impl Program {
    fn new(name: &str, source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-driver-entry-return-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let source_path = root.with_extension("sl");
        std::fs::write(&source_path, source).expect("the test source is writable");
        Self {
            source: source_path,
            binary: root,
        }
    }

    /// Builds the program, applying `optimization` when one is named.
    fn build(&self, optimization: Option<&str>) -> Output {
        self.build_with(optimization, &[], None)
    }

    /// Builds the program with extra compiler arguments.
    ///
    /// `stdlib` overrides where the compiler looks for a standard library; a
    /// missing path proves a mode needs none.
    fn build_with(
        &self,
        optimization: Option<&str>,
        arguments: &[&str],
        stdlib: Option<&Path>,
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sealc"));
        command.arg("build").args(arguments);
        command.arg(&self.source).arg("-o").arg(&self.binary);
        if let Some(level) = optimization {
            command.arg("-O").arg(level);
        }
        if let Some(stdlib) = stdlib {
            command.env("SEAL_STDLIB", stdlib);
        }
        command.output().expect("the compiler runs")
    }

    /// A library location that holds nothing, so a mode that needs no library
    /// cannot read one by accident.
    fn absent_stdlib(&self) -> PathBuf {
        self.source.with_extension("absent-stdlib")
    }

    /// Builds at the requested levels and asserts the process status.
    fn assert_status(&self, expected: i32, name: &str) {
        self.assert_status_with(expected, name, &[]);
    }

    /// Builds at the requested levels with extra arguments and asserts the
    /// process status.
    fn assert_status_with(&self, expected: i32, name: &str, arguments: &[&str]) {
        let stdlib = arguments
            .contains(&"--no-stdlib")
            .then(|| self.absent_stdlib());
        for optimization in [None, Some("2")] {
            let level = optimization.unwrap_or("0");
            let compile = self.build_with(optimization, arguments, stdlib.as_deref());
            assert!(
                compile.status.success(),
                "{name} failed to build at -O{level}: {}",
                String::from_utf8_lossy(&compile.stderr)
            );
            let run = Command::new(&self.binary)
                .output()
                .expect("the built program runs");
            assert_eq!(
                run.status.code(),
                Some(expected),
                "{name} exited with the wrong status at -O{level}: {}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.source);
        let _ = std::fs::remove_file(&self.binary);
    }
}

#[test]
fn ok_and_err_use_the_core_status() {
    let ok = Program::new("ok", "func main() -> Result<(), i32> { Result::Ok(()) }");
    ok.assert_status(0, "Result::Ok");

    let error = Program::new("error", "func main() -> Result<(), i32> { Result::Err(3) }");
    error.assert_status(1, "Result::Err");
}

#[test]
fn the_question_mark_operator_propagates_from_the_entry() {
    let source = "\
func parse(value: i32) -> Result<i32, i32> { \
    if value < 0 { Result::Err(5) } else { Result::Ok(value) } \
} \
func main() -> Result<(), i32> { \
    let value = parse(-1)?; \
    let _ = value; \
    Result::Ok(()) \
}";
    Program::new("question-mark", source).assert_status(1, "`?` failure");

    let accepted = "\
func parse(value: i32) -> Result<i32, i32> { \
    if value < 0 { Result::Err(5) } else { Result::Ok(value) } \
} \
func main() -> Result<(), i32> { \
    let value = parse(5)?; \
    if value != 5 { return Result::Err(6); } \
    Result::Ok(()) \
}";
    Program::new("question-mark-ok", accepted).assert_status(0, "`?` success");
}

#[test]
fn a_payload_destructor_runs_before_the_process_exits() {
    // The destructor terminates the process itself. The observation is the
    // status: it can only be `9` when the payload is dropped while the
    // conversion runs, before the wrapper returns the converted status.
    for (name, body) in [
        ("ok", "Result::Ok(payload())"),
        ("err", "Result::Err(payload())"),
    ] {
        let source = format!(
            "\
struct Payload {{ value: i32 }} \
impl Drop for Payload {{ \
    func drop(self: *mut Payload) {{ \
        let value = (*self).value; \
        let _ = value; \
        exit(9); \
    }} \
}} \
func payload() -> Payload {{ Payload {{ value: 1 }} }} \
func main() -> Result<Payload, Payload> {{ {body} }}"
        );
        Program::new(&format!("drop-{name}"), &source).assert_status(9, name);
    }
}

#[test]
fn a_tracked_entry_reports_the_process_entry() {
    let program = Program::new(
        "tracked",
        "\
@track_caller
func main() -> Result<(), i32> {
    panic(\"entry\")
}",
    );
    let compile = program.build(Some("0"));
    assert!(
        compile.status.success(),
        "the tracked entry failed to build: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new(&program.binary)
        .output()
        .expect("the built program runs");
    assert_eq!(run.status.code(), Some(101), "the panic did not unwind");
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("panic: entry at <entry>:0:0"),
        "the tracked entry reported the wrong location: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

/// A local type with its own exit status, usable with no library at all.
const CUSTOM: &str = "\
enum Outcome { Failure, Success } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { \
        match self { \
            Outcome::Failure => 4, \
            Outcome::Success => 0, \
        } \
    } \
}";

#[test]
fn no_stdlib_keeps_the_scalar_and_custom_entries() {
    Program::new("no-stdlib-i32", "func main() -> i32 { 3 }").assert_status_with(
        3,
        "i32",
        &["--no-stdlib"],
    );
    Program::new("no-stdlib-unit", "func main() { }").assert_status_with(
        0,
        "unit",
        &["--no-stdlib"],
    );
    Program::new(
        "no-stdlib-custom",
        &format!("{CUSTOM} func main() -> Outcome {{ Outcome::Failure }}"),
    )
    .assert_status_with(4, "custom", &["--no-stdlib"]);
}

#[test]
fn core_only_keeps_result_and_custom_entries() {
    Program::new(
        "core-only-ok",
        "func main() -> Result<(), i32> { Result::Ok(()) }",
    )
    .assert_status_with(0, "Result::Ok", &["--core-only"]);
    Program::new(
        "core-only-err",
        "func main() -> Result<(), i32> { Result::Err(5) }",
    )
    .assert_status_with(1, "Result::Err", &["--core-only"]);
    Program::new(
        "core-only-custom",
        &format!("{CUSTOM} func main() -> Outcome {{ Outcome::Success }}"),
    )
    .assert_status_with(0, "custom", &["--core-only"]);
}

#[test]
fn no_stdlib_result_is_an_ordinary_unresolved_type() {
    let program = Program::new(
        "no-stdlib-result",
        "func main() -> Result<(), i32> { Result::Err(5) }",
    );
    let stdlib = program.absent_stdlib();
    let compile = program.build_with(None, &["--no-stdlib"], Some(&stdlib));
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert_eq!(compile.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E2002]"), "{stderr}");
    assert!(stderr.contains("cannot find type `Result`"), "{stderr}");
    assert!(
        !stderr.contains("E6001"),
        "a missing type must not become an entry error: {stderr}"
    );
}

#[test]
fn the_entry_return_diagnostic_points_at_the_definition_and_names_the_form() {
    let primitive = Program::new("diag-primitive", "func main() -> bool {\n  true\n}\n");
    let compile = primitive.build(None);
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert_eq!(compile.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("error[E6001]: invalid entry point"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("--> {}:1:1", primitive.source.display())),
        "the span is the definition: {stderr}"
    );
    assert!(
        stderr.contains("this entry point returns `bool`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("= help: return `i32`, `()`, or `Result<T, E>`"),
        "{stderr}"
    );

    let local = Program::new(
        "diag-local",
        "struct Plain { value: i32 }\nfunc main() -> Plain {\n  Plain { value: 1 }\n}\n",
    );
    let compile = local.build(None);
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert_eq!(compile.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("--> {}:2:1", local.source.display())),
        "the span is the definition: {stderr}"
    );
    assert!(
        stderr.contains("`Plain` does not implement `EntryReturn`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("= help: implement `EntryReturn` for this type"),
        "a local type gets the implementable fix: {stderr}"
    );
}

#[test]
fn every_unsupported_form_reports_its_own_cause_without_a_cascade() {
    for (name, source, code, fragment) in [
        (
            "never",
            "func main() -> ! {\n  panic(\"never\")\n}\n",
            "E1004",
            "expected a type",
        ),
        (
            "dyn-reference",
            "func main() -> *dyn EntryReturn {\n  panic(\"object\")\n}\n",
            "E2065",
            "cannot be used as a trait object",
        ),
        (
            "dyn-value",
            "func main() -> dyn EntryReturn {\n  panic(\"object\")\n}\n",
            "E2065",
            "cannot be used as a trait object",
        ),
        (
            "alias-projection",
            "trait Pick { type Item; }\n\
             type Alias = <Missing as Pick>::Item;\n\
             func main() -> Alias {\n  panic(\"alias\")\n}\n",
            "E2002",
            "cannot find type `Missing`",
        ),
    ] {
        let program = Program::new(&format!("form-{name}"), source);
        let compile = program.build(None);
        let stderr = String::from_utf8_lossy(&compile.stderr);
        assert_eq!(compile.status.code(), Some(1), "{name}: {stderr}");
        assert!(
            stderr.contains(&format!("error[{code}]")),
            "{name}: expected {code}: {stderr}"
        );
        assert!(stderr.contains(fragment), "{name}: {stderr}");
        assert!(
            !stderr.contains("E6001"),
            "{name}: the entry error would repeat a cause already reported: {stderr}"
        );
    }
}

#[test]
fn a_parameterized_entry_keeps_its_signature_error() {
    let program = Program::new("parameters", "func main(value: i32) {}\n");
    let compile = program.build(None);
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert_eq!(compile.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E6001]"), "{stderr}");
    assert!(
        stderr.contains("the entry point must take no parameters, but it declares 1"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("must return"),
        "the signature error comes before the return contract: {stderr}"
    );
}

#[test]
fn a_tracked_conversion_method_is_rejected() {
    let source = "\
enum Outcome { Failure } \
impl EntryReturn for Outcome { \
    @track_caller \
    func into_exit_code(self: Outcome) -> i32 { 1 } \
} \
func main() -> Outcome { Outcome::Failure }";
    let program = Program::new("tracked-conversion", source);
    let compile = program.build(None);
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert_eq!(compile.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("error[E2120]"), "{stderr}");
    assert!(stderr.contains("not allowed on a trait method"), "{stderr}");
}

#[test]
fn an_entry_return_that_cannot_convert_reports_e6001() {
    for (name, source, fragment) in [
        ("bool", "func main() -> bool { true }", "returns `bool`"),
        ("i64", "func main() -> i64 { 1 as i64 }", "returns `i64`"),
        (
            "struct",
            "struct Plain { value: i32 } func main() -> Plain { Plain { value: 1 } }",
            "`Plain` does not implement `EntryReturn`",
        ),
    ] {
        let program = Program::new(&format!("invalid-{name}"), source);
        let compile = program.build(None);
        let stderr = String::from_utf8_lossy(&compile.stderr);
        assert_eq!(compile.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.contains("error[E6001]"), "{name}: {stderr}");
        assert!(stderr.contains(fragment), "{name}: {stderr}");
        assert!(
            !program.binary.exists(),
            "{name}: a rejected entry must not produce an artifact"
        );
    }
}
