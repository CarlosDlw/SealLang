//! Command-line acceptance for the entry exit contract.
//!
//! Every test builds a real program with the bundled core library and observes
//! the process status, so the conversion is exercised exactly as the linker and
//! the operating system see it.

use std::path::PathBuf;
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_sealc"));
        command
            .arg("build")
            .arg(&self.source)
            .arg("-o")
            .arg(&self.binary);
        if let Some(level) = optimization {
            command.arg("-O").arg(level);
        }
        command.output().expect("the compiler runs")
    }

    /// Builds at the requested levels and asserts the process status.
    fn assert_status(&self, expected: i32, name: &str) {
        for optimization in [None, Some("2")] {
            let level = optimization.unwrap_or("0");
            let compile = self.build(optimization);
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
