//! Invocation and emission of a supermacro in expression position.
//!
//! A fixture declares the contract types the standard library will own
//! (`Expansion<M>`, `Outcome<M>`, the mode markers, and `Invocation`). The
//! compiler recognizes the outcome by variant name, so those declarations and
//! the library's are one contract.
//!
//! The tests run the real compiler: the checks are observed as rendered
//! diagnostics, and an expansion that produces a value is observed by building
//! and running the program.

mod support;

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use support::{SourceFile, reject};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// The contract types a bang fixture declares.
const BANG_TYPES: &str = "\
public struct Expansion<M> { stream: usize }
public enum Outcome<M> { Ok(Expansion<M>), Failed(*str), Partial(Expansion<M>, *str) }
public struct Expr { a: u64 }
public struct Item { a: u64 }
public struct Invocation { stream: usize }
";

/// The contract types an attribute fixture declares.
const ATTRIBUTE_TYPES: &str = "\
public struct Expansion<M> { stream: usize }
public enum Outcome<M> { Ok(Expansion<M>), Failed(*str), Partial(Expansion<M>, *str) }
public struct Items { a: u64 }
public struct AttributeInput { a: u64 }
";

/// Returns a bang fixture: the contract types, then `body`.
fn bang(body: &str) -> String {
    format!("{BANG_TYPES}{body}")
}

/// A temporary source file and the program built from it.
struct Program {
    source: PathBuf,
    binary: PathBuf,
}

impl Program {
    /// Writes `source` to a temporary file the test owns.
    fn new(name: &str, source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-driver-supermacros-{}-{}-{name}",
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

    /// Builds the program.
    fn build(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(&self.source)
            .arg("-o")
            .arg(&self.binary)
            .output()
            .expect("the compiler runs")
    }

    /// Builds the program, runs it, and returns the exit status.
    fn run(&self, name: &str) -> i32 {
        let compile = self.build();
        assert!(
            compile.status.success(),
            "{name}: the program did not build: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = Command::new(&self.binary)
            .output()
            .expect("the built program runs");
        run.status
            .code()
            .unwrap_or_else(|| panic!("{name}: the program did not exit: {run:?}"))
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.source);
        let _ = std::fs::remove_file(&self.binary);
    }
}

/// The definition that returns its invocation unchanged.
const PASSTHROUGH: &str = "\
@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
    Outcome::Ok(Expansion { stream: input.stream })
}

";

/// The definition that emits tokens it lexed itself.
const BUILDER: &str = "\
@supermacro
func build(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"6 * 7\") })
}

";

#[test]
fn a_passthrough_expansion_lowers_its_input() {
    let source = bang(&format!(
        "{PASSTHROUGH}public func choose() -> u64 {{ pass!(1 + 2) }}\n"
    ));
    let file = SourceFile::new("supermacro-passthrough", &source);
    let output = file.check();
    assert!(
        output.status.success(),
        "the call should expand to `1 + 2`: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_passthrough_expansion_replaces_the_call() {
    // The tokens the macro returned are the ones lowered: the argument is read
    // where the call stood, so a `bool` in a `u64` position is the type error
    // the expansion produced.
    let source = bang(&format!(
        "{PASSTHROUGH}public func choose() -> u64 {{ pass!(true) }}\n"
    ));
    let file = SourceFile::new("supermacro-substituted", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("error[E3001]") && stderr.contains("expected `u64`, found `bool`"),
        "the argument is checked at the call site: {stderr}"
    );
}

#[test]
fn an_expansion_runs_at_the_call_site() {
    let source = bang(&format!(
        "{PASSTHROUGH}public func main() -> i32 {{ pass!(7 + 2) as i32 }}\n"
    ));
    let program = Program::new("supermacro-passthrough-run", &source);
    assert_eq!(program.run("passthrough"), 9, "the expansion evaluates");
}

#[test]
fn an_expansion_builds_tokens() {
    let source = bang(&format!(
        "{BUILDER}public func main() -> i32 {{ build!() as i32 }}\n"
    ));
    let program = Program::new("supermacro-build-run", &source);
    assert_eq!(program.run("build"), 42, "the emitted tokens evaluate");
}

#[test]
fn an_invocation_without_arguments_has_an_empty_stream() {
    let source = bang(
        "\
@supermacro
func emptiness(input: Invocation) -> Outcome<Expr> {
    let mut tokens = token_lex(\"22\");
    if token_is_empty(input.stream) {
        tokens = token_lex(\"11\");
    }
    Outcome::Ok(Expansion { stream: tokens })
}

public func main() -> i32 { emptiness!() as i32 }
",
    );
    let program = Program::new("supermacro-empty-run", &source);
    assert_eq!(
        program.run("empty"),
        11,
        "`emptiness!()` passes a stream with no tokens"
    );
}

#[test]
fn a_call_in_a_nested_expression_lowers_in_place() {
    let source = bang(&format!(
        "{PASSTHROUGH}public func main() -> i32 {{ 1 + pass!(2) as i32 }}\n"
    ));
    let program = Program::new("supermacro-nested-run", &source);
    assert_eq!(
        program.run("nested"),
        3,
        "the expansion keeps the operators around it"
    );
}

#[test]
fn a_comma_separated_argument_group_is_one_token_stream() {
    // The group's contents are the stream: two names and the comma between them
    // are three tokens, and the macro sees them without any splitting.
    let source = bang(
        "\
@supermacro
func count(input: Invocation) -> Outcome<Expr> {
    let mut tokens = token_lex(\"0\");
    if token_len(input.stream) == 3 {
        tokens = token_lex(\"1\");
    }
    Outcome::Ok(Expansion { stream: tokens })
}

public func main() -> i32 { count!(a, b) as i32 }
",
    );
    let program = Program::new("supermacro-comma-run", &source);
    assert_eq!(
        program.run("comma"),
        1,
        "`count!(a, b)` passes two names and a comma"
    );
}

#[test]
fn an_empty_expansion_is_e2330() {
    let source = bang(
        "\
@supermacro
func silence(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_empty() })
}

public func main() -> i32 { silence!() as i32 }
",
    );
    reject(
        "supermacro-empty-expansion",
        &source,
        "E2330",
        "do not parse here",
    );
}

#[test]
fn a_misplaced_expression_macro_is_e2311() {
    let source = bang(
        "\
@supermacro
func items(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_empty() })
}

public func main() -> i32 { items!() as i32 }
",
    );
    reject(
        "supermacro-position",
        &source,
        "E2311",
        "`items` produces `Item`, but a call here needs an expression",
    );
}

#[test]
fn an_attribute_macro_called_with_a_bang_is_e2316() {
    let source = format!(
        "{ATTRIBUTE_TYPES}\
@supermacro(form = attribute)
func inject(input: AttributeInput) -> Outcome<Items> {{
    let _ = input;
    Outcome::Ok(Expansion {{ stream: token_empty() }})
}}

public func main() -> i32 {{ inject!() as i32 }}
"
    );
    reject(
        "supermacro-form",
        &source,
        "E2316",
        "`inject` is declared with the `attribute` form, so it is not called with `!`",
    );
}

#[test]
fn an_expansion_that_does_not_parse_is_e2330() {
    let source = bang(
        "\
@supermacro
func broken(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"1 +\") })
}

public func main() -> i32 { broken!() as i32 }
",
    );
    let output = reject(
        "supermacro-parse",
        &source,
        "E2330",
        "expected an expression",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1 +"),
        "the diagnostic shows the tokens that failed: {stderr}"
    );
}

#[test]
fn a_refused_invocation_is_e2301() {
    let source = bang(
        "\
@supermacro
func refuses(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Failed(\"expected a literal\")
}

public func main() -> i32 { refuses!(x) as i32 }
",
    );
    reject(
        "supermacro-refused",
        &source,
        "E2301",
        "`refuses` refused the invocation: expected a literal",
    );
}

#[test]
fn a_macro_body_cannot_call_an_ordinary_function() {
    // The definition is compiled before the package's bodies, so an ordinary
    // callee has no code in the interpreter. The call is reported at the call
    // site instead of faulting while the macro runs.
    let source = bang(
        "\
public func make<M>(stream: usize) -> Outcome<M> {
    Outcome::Ok(Expansion { stream: stream })
}

@supermacro
func forwarded(input: Invocation) -> Outcome<Expr> {
    make(input.stream)
}

public func choose() -> u64 { forwarded!(1 + 2) }
",
    );
    reject(
        "supermacro-ordinary-call",
        &source,
        "E2363",
        "`make` is not available while a macro runs",
    );
}

#[test]
fn a_macro_body_cannot_call_a_method() {
    let source = bang(
        "\
public struct Tokens { length: usize }

impl Tokens {
    public func len(self: *Tokens) -> usize {
        (*self).length
    }
}

@supermacro
func counted(input: Invocation) -> Outcome<Expr> {
    let tokens = Tokens { length: input.stream };
    Outcome::Ok(Expansion { stream: tokens.len() })
}

public func choose() -> u64 { counted!(1) }
",
    );
    reject(
        "supermacro-method-call",
        &source,
        "E2363",
        "`len` is not available while a macro runs",
    );
}

#[test]
fn a_partial_expansion_reports_a_warning() {
    let source = bang(
        "\
@supermacro
func partly(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Partial(Expansion { stream: token_lex(\"5\") }, \"a rough expansion\")
}

public func main() -> i32 { partly!() as i32 }
",
    );
    let file = SourceFile::new("supermacro-partial", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "a partial expansion still expands: {stderr}"
    );
    assert!(
        stderr.contains("warning: `partly`: a rough expansion"),
        "the macro's message is reported: {stderr}"
    );
}
