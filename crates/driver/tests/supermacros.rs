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

#[path = "supermacros/attribute.rs"]
mod attribute;
#[path = "supermacros/derive.rs"]
mod derive;
#[path = "supermacros/expand.rs"]
mod expand;
#[path = "supermacros/fixed_point.rs"]
mod fixed_point;
#[path = "supermacros/helpers.rs"]
mod helpers;
#[path = "supermacros/hygiene.rs"]
mod hygiene;
#[path = "supermacros/roundtrip.rs"]
mod roundtrip;
#[path = "supermacros/signature.rs"]
mod signature;
mod support;

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use support::{SourceFile, reject};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// The contract types a bang fixture declares.
///
/// The parameter is the standard library's `Invocation`: the compiler knows a
/// handle by the declaration it is, not by its shape, so a fixture that declared
/// its own would be a type the parser has to build.
const BANG_TYPES: &str = "\
use std::supermacro::Invocation;
use std::supermacro::raw::diag_new;
public struct Expansion<M> { stream: usize }
public struct Diagnostic { handle: usize }
public enum Outcome<M> { Ok(Expansion<M>), Failed(Diagnostic), Partial(Expansion<M>, Diagnostic) }
public struct Expr { a: u64 }
public struct Item { a: u64 }
public struct Items { a: u64 }

@macro_helper
public func refusal(message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(0, 0, message) }
}

@macro_helper
public func warning(message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(1, 0, message) }
}
";

/// The contract types an attribute fixture declares.
const ATTRIBUTE_TYPES: &str = "\
use std::supermacro::raw::diag_new;
public struct Expansion<M> { stream: usize }
public struct Diagnostic { handle: usize }
public enum Outcome<M> { Ok(Expansion<M>), Failed(Diagnostic), Partial(Expansion<M>, Diagnostic) }
public struct Items { a: u64 }
public struct AttributeInput { a: u64 }

@macro_helper
public func refusal(message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(0, 0, message) }
}
";

/// A definition that emits the caller's tokens as a list of items.
const CAPTURE_ITEMS: &str = "\
@supermacro
func emit(input: Invocation) -> Outcome<Items> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

";

/// A definition that emits the caller's tokens as exactly one item.
const CAPTURE_ITEM: &str = "\
@supermacro
func emit_one(input: Invocation) -> Outcome<Item> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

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
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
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
    if token_is_empty(input.tokens().handle()) {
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
    if token_len(input.tokens().handle()) == 3 {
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
fn any_delimiter_group_is_one_invocation() {
    // The invocation's group is the argument token stream, so braces and
    // brackets are as valid as parentheses; the parser already accepts them.
    let source = bang(
        "\
@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

public func main() -> i32 { pass!{1} + pass![2] }
",
    );
    let program = Program::new("supermacro-delimiters", &source);
    assert_eq!(program.run("delimiters"), 3);
}

#[test]
fn a_call_inside_a_closure_body_lowers() {
    let source = bang(
        "\
@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

public func main() -> i32 {
    let closure = || pass!(1 + 2) as i32;
    closure()
}
",
    );
    let program = Program::new("supermacro-closure-call", &source);
    assert_eq!(
        program.run("closure"),
        3,
        "the call inside the body expanded"
    );
}

#[test]
fn the_pair_maps_to_the_innermost_shape() {
    // PD13: one definition, two shapes. A repetition inside the expansion is
    // E2315; the same pair closing a cycle through a helper body is E2360.
    let direct = bang(
        "\
@supermacro
func recur(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    let _ = recur!(1);
    Outcome::Failed(refusal(\"unreachable\"))
}

func main() -> i32 { recur!(1) as i32 }
",
    );
    reject(
        "supermacro-pd13-direct",
        &direct,
        "E2315",
        "expands to a call to itself",
    );

    let through_helper = bang(
        "\
public func helper() -> Outcome<Expr> {
    let _ = recur!(1);
    Outcome::Failed(refusal(\"unreachable\"))
}

@supermacro
func recur(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    helper()
}

func main() -> i32 { recur!(1) as i32 }
",
    );
    reject(
        "supermacro-pd13-helper",
        &through_helper,
        "E2360",
        "`helper` invokes `recur` while `recur` is being compiled",
    );
}

#[test]
fn a_self_expansion_with_a_different_input_terminates() {
    // PD13: the same definition may appear on the chain again when the input
    // shrank, so this is not E2315; each expansion consumes one argument and the
    // innermost one emits `0`.
    let source = bang(
        "\
@supermacro
func countdown(input: Invocation) -> Outcome<Expr> {
    let length = token_len(input.tokens().handle());
    if length <= 1 {
        Outcome::Ok(Expansion { stream: token_lex(\"0\") })
    } else {
        let rest = token_group(token_slice(input.tokens().handle(), 2, length));
        Outcome::Ok(Expansion { stream: token_concat(token_lex(\"countdown!\"), rest) })
    }
}

func main() -> i32 { countdown!(1, 2, 3) as i32 }
",
    );
    let program = Program::new("supermacro-countdown", &source);
    let compile = program.build();
    let stderr = String::from_utf8_lossy(&compile.stderr);
    assert!(
        compile.status.success(),
        "a shrinking recursion terminates: {stderr}"
    );
    assert!(
        !stderr.contains("E2315"),
        "a call with a different input is not a repetition: {stderr}"
    );
    assert_eq!(program.run("countdown"), 0);
}

#[test]
fn a_nested_call_in_a_macro_body_expands_through_the_host() {
    let source = bang(
        "\
@supermacro
func inner(input: Invocation) -> Outcome<Expr> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
    let _ = inner!(1);
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

func main() -> i32 { outer!(2) as i32 }
",
    );
    let source = SourceFile::new("supermacro-nested-body", &source);
    let output = source.check();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expanded = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("expand")
        .arg(source.path())
        .output()
        .expect("the compiler runs");
    assert!(
        expanded.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&expanded.stderr)
    );
    let records = String::from_utf8_lossy(&expanded.stdout);
    assert!(
        records.contains("inner! (supermacro"),
        "the body's call has its own record: {records}"
    );
    assert!(
        records.contains("outer! (supermacro"),
        "the caller has its record: {records}"
    );
}

#[test]
fn a_failed_outcome_expands_to_unit() {
    // A refusal leaves an error expression, which type-checks as unit instead of
    // adding a second diagnostic about the surrounding statement.
    let source = bang(
        "\
@supermacro
func refuses(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Failed(refusal(\"no\"))
}

public func main() {
    refuses!(x);
}
",
    );
    let file = SourceFile::new("supermacro-failed-unit", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a refused invocation fails the build: {stderr}"
    );
    assert!(
        stderr.contains("error: no"),
        "the macro's diagnostic is the report: {stderr}"
    );
    assert!(
        !stderr.contains("E3001"),
        "the error expression stands for the failed expansion: {stderr}"
    );
}

#[test]
fn a_refused_invocation_reports_the_macro_diagnostic() {
    let source = bang(
        "\
@supermacro
func refuses(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Failed(refusal(\"expected a literal\"))
}

public func main() -> i32 { refuses!(x) as i32 }
",
    );
    let file = SourceFile::new("supermacro-refused", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "the refusal fails the build");
    assert!(
        stderr.contains("error: expected a literal"),
        "the refusal is reported with the macro's own message: {stderr}"
    );
    assert!(
        !stderr.contains("error[E"),
        "a macro-authored diagnostic carries no compiler code: {stderr}"
    );
    assert!(
        !stderr.contains("E2330"),
        "the refusal is the report, not a parse error of the empty expansion: {stderr}"
    );
}

#[test]
fn a_macro_body_calls_a_generic_helper() {
    // The helper's body is lowered for the definition's unit, so the interpreter
    // has code to call. The helper is generic, and the interpreter specializes
    // the body with the call's instance.
    let source = bang(
        "\
public func make<M>(stream: usize) -> Outcome<M> {
    Outcome::Ok(Expansion { stream: stream })
}

@supermacro
func forwarded(input: Invocation) -> Outcome<Expr> {
    make(input.tokens().handle())
}

public func main() -> i32 { forwarded!(1 + 2) as i32 }
",
    );
    let program = Program::new("supermacro-helper-run", &source);
    assert_eq!(program.run("helper"), 3, "the helper's tokens evaluate");
}

#[test]
fn a_macro_body_calls_an_inherent_method() {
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
    let tokens = Tokens { length: input.tokens().handle() };
    Outcome::Ok(Expansion { stream: tokens.len() })
}

public func main() -> i32 { counted!(9) as i32 }
",
    );
    let program = Program::new("supermacro-method-run", &source);
    assert_eq!(program.run("method"), 9, "the method ran for the unit");
}

#[test]
fn a_macro_body_calls_a_definition_declared_later() {
    // `outer` is compiled first and its body invokes `inner`, whose declaration
    // comes later. The call compiles the definition on demand, so the order the
    // source declares them in does not matter.
    let source = bang(
        "\
@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    let marker = inner!(0);
    if marker == 1 {
        Outcome::Ok(Expansion { stream: token_lex(\"7 + 2\") })
    } else {
        Outcome::Failed(refusal(\"unexpected marker\"))
    }
}

@supermacro
func inner(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"1\") })
}

public func main() -> i32 { outer!(0) as i32 }
",
    );
    let program = Program::new("supermacro-declared-later", &source);
    assert_eq!(program.run("later"), 9, "the later definition expanded");
}

#[test]
fn the_ancestor_chain_names_both_definitions() {
    // `outer`'s body calls `helper`, and `helper` invokes `outer`. The cycle is
    // named at the invocation that closes it, and the definition that could not
    // be built adds no second diagnostic at the call site.
    let source = bang(
        "\
public func helper() -> Outcome<Expr> {
    outer!(1)
}

@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    helper()
}

public func main() -> i32 { outer!(2) as i32 }
",
    );
    reject(
        "supermacro-definition-cycle",
        &source,
        "E2360",
        "`helper` invokes `outer` while `outer` is being compiled",
    );
}

#[test]
fn a_macro_body_calls_a_closure_and_a_function_pointer() {
    // A closure and a function address are values, not calls: the unit finds
    // both by the expressions that name them, so neither faults at run time.
    let source = bang(
        "\
public func bump(value: usize) -> usize { value + 1 }

@supermacro
func counted(input: Invocation) -> Outcome<Expr> {
    let add = |value: usize| value + 9;
    let pointer: func(usize) -> usize = bump;
    let total = add(0) + pointer(0);
    if total == 10 {
        Outcome::Ok(Expansion { stream: input.tokens().handle() })
    } else {
        Outcome::Failed(refusal(\"the helpers did not run\"))
    }
}

public func main() -> i32 { counted!(7 + 2) as i32 }
",
    );
    let program = Program::new("supermacro-closure-pointer", &source);
    assert_eq!(program.run("closure"), 9, "both helpers ran for the unit");
}

#[test]
fn a_macro_body_calls_a_trait_method() {
    // The call stays symbolic in the generic helper's MIR, so the unit includes
    // every implementation that can answer it, and the interpreter dispatches
    // from the receiver's type while the macro runs.
    let source = bang(
        "\
public trait Size {
    func size(self: *Self) -> usize;
}

public struct Seven { a: u64 }

impl Size for Seven {
    public func size(self: *Seven) -> usize { 7 }
}

public func measure<T: Size>(value: *T) -> usize {
    value.size()
}

@supermacro
func counted(input: Invocation) -> Outcome<Expr> {
    let seven = Seven { a: 1 };
    let total = measure(&seven);
    if total == 7 {
        Outcome::Ok(Expansion { stream: input.tokens().handle() })
    } else {
        Outcome::Failed(refusal(\"the method did not run\"))
    }
}

public func main() -> i32 { counted!(9) as i32 }
",
    );
    let program = Program::new("supermacro-trait-method", &source);
    assert_eq!(program.run("trait"), 9, "the implementation ran");
}

#[test]
fn an_items_expansion_emits_every_declaration() {
    let source = bang(&format!(
        "{CAPTURE_ITEMS}emit!(func first() -> u64 {{ 1 }} func second() -> u64 {{ 2 }});\npublic func main() -> i32 {{ (first() + second()) as i32 }}\n"
    ));
    let program = Program::new("supermacro-items", &source);
    assert_eq!(program.run("items"), 3);
}

#[test]
fn an_item_expansion_with_two_items_is_e2330() {
    let source = bang(&format!(
        "{CAPTURE_ITEM}emit_one!(func first() -> u64 {{ 1 }} func second() -> u64 {{ 2 }});\npublic func main() -> i32 {{ 0 }}\n"
    ));
    reject(
        "supermacro-item-strict",
        &source,
        "E2330",
        "do not parse here",
    );
}

#[test]
fn an_items_expansion_may_be_empty() {
    let source = bang(
        "\
@supermacro
func nothing(input: Invocation) -> Outcome<Items> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_empty() })
}

nothing!();

public func main() -> i32 { 0 }
",
    );
    let program = Program::new("supermacro-items-empty", &source);
    assert_eq!(program.run("empty"), 0);
}

#[test]
fn a_generated_module_is_e2331() {
    let source = bang(&format!(
        "{CAPTURE_ITEM}emit_one!(module child;);\n\npublic func main() -> i32 {{ 0 }}\n"
    ));
    reject(
        "supermacro-generated-module",
        &source,
        "E2331",
        "a macro cannot generate a module",
    );
}

#[test]
fn a_generated_supermacro_is_e2331() {
    let source = bang(&format!(
        "{CAPTURE_ITEM}emit_one!(@supermacro func inner(input: Invocation) -> Outcome<Expr> {{ Outcome::Failed(refusal(\"never\")) }});\n\npublic func main() -> i32 {{ 0 }}\n"
    ));
    reject(
        "supermacro-generated-supermacro",
        &source,
        "E2331",
        "a macro cannot generate a `@supermacro` declaration",
    );
}

#[test]
fn a_generated_orphan_impl_is_e2331() {
    let source = bang(&format!(
        "{CAPTURE_ITEM}emit_one!(impl Copy for u64 {{}});\n\npublic func main() -> i32 {{ 0 }}\n"
    ));
    reject(
        "supermacro-generated-orphan",
        &source,
        "E2331",
        "a macro cannot generate an implementation",
    );
}

#[test]
fn a_generated_duplicate_name_is_e2332() {
    let source = bang(&format!(
        "{CAPTURE_ITEMS}emit!(func repeat() -> u64 {{ 1 }} func repeat() -> u64 {{ 2 }});\npublic func main() -> i32 {{ 0 }}\n"
    ));
    reject(
        "supermacro-generated-duplicate",
        &source,
        "E2332",
        "is defined twice",
    );
}

#[test]
fn a_generated_literal_public_name_is_e2333() {
    let source = bang(
        "\
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"public func hidden() -> u64 { 1 }\") })
}

make!();

public func main() -> i32 { 0 }
",
    );
    reject(
        "supermacro-generated-public-literal",
        &source,
        "E2333",
        "is not visible to the code around the call",
    );
}

#[test]
fn a_generated_literal_private_name_is_accepted() {
    let source = bang(
        "\
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"func hidden() -> u64 { 1 }\") })
}

make!();

public func main() -> i32 { 0 }
",
    );
    let file = SourceFile::new("supermacro-generated-private", &source);
    let output = file.check();
    assert!(
        output.status.success(),
        "a private generated name is not caller-visible, and that is allowed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_generated_body_error_points_at_the_macro() {
    let source = bang(
        "\
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"func generated() -> u64 { missing_name }\") })
}

make!();

public func main() -> i32 { 0 }
",
    );
    let file = SourceFile::new("supermacro-generated-body-error", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the body fails to check: {stderr}"
    );
    assert!(
        stderr.contains("error[E2002]") && stderr.contains("missing_name"),
        "the generated body's error is reported: {stderr}"
    );
    assert!(
        stderr.contains("<supermacro:0>"),
        "the label stays on the generated declaration: {stderr}"
    );
    let call_line = source
        .lines()
        .position(|line| line == "make!();")
        .expect("the fixture has the call")
        + 1;
    let call_site = format!("{}:{call_line}:1", file.path().display());
    assert!(
        stderr.contains("this error is inside the expansion at") && stderr.contains(&call_site),
        "the error names the macro call at {call_site}: {stderr}"
    );
}

#[test]
fn a_generated_signature_error_names_the_macro() {
    let source = bang(
        "\
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex(\"func generated(value: MissingType) {}\") })
}

make!();

public func main() -> i32 { 0 }
",
    );
    let file = SourceFile::new("supermacro-generated-signature-error", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the signature fails to check: {stderr}"
    );
    assert!(
        stderr.contains("error[E2002]") && stderr.contains("MissingType"),
        "the generated signature's error is reported: {stderr}"
    );
    assert!(
        stderr.contains("<supermacro:0>"),
        "the label stays on the generated declaration: {stderr}"
    );
    let call_line = source
        .lines()
        .position(|line| line == "make!();")
        .expect("the fixture has the call")
        + 1;
    let call_site = format!("{}:{call_line}:1", file.path().display());
    assert!(
        stderr.contains("this error is inside the expansion at") && stderr.contains(&call_site),
        "the error names the macro call at {call_site}: {stderr}"
    );
}

#[test]
fn a_partial_expansion_reports_a_warning() {
    let source = bang(
        "\
@supermacro
func partly(input: Invocation) -> Outcome<Expr> {
    let _ = input;
    Outcome::Partial(Expansion { stream: token_lex(\"5\") }, warning(\"a rough expansion\"))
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
        stderr.contains("warning: a rough expansion"),
        "the macro's diagnostic is reported: {stderr}"
    );
}
