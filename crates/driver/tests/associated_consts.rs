//! End-to-end acceptance and diagnostics for associated constants.
//!
//! Every case here runs the real pipeline. An accepted program is checked with
//! code generation enabled, so the value produced by constant evaluation is
//! emitted, and the programs whose value the process returns are built and run.
//! The rejections pin the diagnostics a user sees when no implementation answers
//! a read, when two constants form a cycle, and when an initializer cannot finish.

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
            "seal-driver-associated-consts-{}-{}-{name}",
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

    /// Checks the program with code generation enabled.
    fn check_codegen(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("check")
            .arg("--check-codegen")
            .arg(&self.source)
            .output()
            .expect("the compiler runs")
    }

    /// Builds the program into the temporary executable.
    fn build(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(&self.source)
            .arg("-o")
            .arg(&self.binary)
            .output()
            .expect("the compiler runs")
    }

    /// Builds the program and returns the status its process exits with.
    fn run(&self, name: &str) -> i32 {
        let compile = self.build();
        assert!(
            compile.status.success(),
            "{name} failed to build: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = Command::new(&self.binary)
            .output()
            .expect("the built program runs");
        assert!(
            run.stderr.is_empty(),
            "{name} wrote to stderr: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        run.status.code().expect("the program exited normally")
    }

    /// Returns the rendered diagnostics of a check.
    fn diagnostics(&self) -> String {
        String::from_utf8_lossy(&self.check_codegen().stderr).into_owned()
    }

    fn path(&self) -> &Path {
        &self.source
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.source);
        let _ = std::fs::remove_file(&self.binary);
    }
}

/// Checks `source` and requires the `code` diagnostic with `fragment`.
fn reject(name: &str, source: &str, code: &str, fragment: &str) {
    let program = Program::new(name, source);
    let stderr = program.diagnostics();
    assert!(
        stderr.contains(&format!("error[{code}]")),
        "{name}: expected {code}, got: {stderr}"
    );
    assert!(
        stderr.contains(fragment),
        "{name}: expected {fragment:?} in: {stderr}"
    );
    assert!(
        stderr.contains(&format!("--> {}", program.path().display())),
        "{name}: the diagnostic has no rendered source location: {stderr}"
    );
}

#[test]
fn an_implementation_constant_returns_the_value_its_initializer_produces() {
    let program = Program::new(
        "impl-const",
        "\
         trait Limit { const MAX: i32; }\n\
         struct Counter { hits: i32 }\n\
         impl Limit for Counter { const MAX: i32 = 42; }\n\
         func main() -> i32 { Counter::MAX }\n",
    );
    assert_eq!(program.run("impl-const"), 42);
}

#[test]
fn a_generic_implementation_is_evaluated_once_per_instance() {
    let program = Program::new(
        "generic-impl-const",
        "\
         trait Bits { const SIZE: usize; }\n\
         impl<T> Bits for T { const SIZE: usize = size_of::<T>(); }\n\
         func main() -> i32 { \
             <u8 as Bits>::SIZE as i32 * 10 + <u32 as Bits>::SIZE as i32 \
         }\n",
    );
    assert_eq!(program.run("generic-impl-const"), 14);
}

#[test]
fn a_type_qualified_read_of_a_generic_implementation_uses_the_written_arguments() {
    let program = Program::new(
        "generic-impl-shorthand",
        "\
         trait Bits { const SIZE: usize; }\n\
         struct Pair<T> { first: T }\n\
         impl<T> Bits for Pair<T> { const SIZE: usize = size_of::<T>(); }\n\
         func main() -> i32 { \
             Pair::<u8>::SIZE as i32 * 10 + Pair::<u32>::SIZE as i32 \
         }\n",
    );
    assert_eq!(program.run("generic-impl-shorthand"), 14);
}

#[test]
fn a_blanket_implementation_answers_a_type_qualified_read() {
    let program = Program::new(
        "blanket-impl-shorthand",
        "\
         trait Bits { const SIZE: usize; }\n\
         struct Counter { hits: i32 }\n\
         impl<T> Bits for T { const SIZE: usize = size_of::<T>(); }\n\
         func main() -> i32 { Counter::SIZE as i32 }\n",
    );
    assert_eq!(program.run("blanket-impl-shorthand"), 4);
}

#[test]
fn a_primitive_reads_a_constant_from_the_implementation_for_that_primitive() {
    let program = Program::new(
        "primitive-impl-const",
        "\
         trait Bits { const SIZE: usize; }\n\
         impl Bits for u8 { const SIZE: usize = 1; }\n\
         func main() -> i32 { u8::SIZE as i32 + 41 }\n",
    );
    assert_eq!(program.run("primitive-impl-const"), 42);
}

#[test]
fn a_blanket_implementation_answers_a_primitive_read() {
    let program = Program::new(
        "primitive-blanket-const",
        "\
         trait Bits { const SIZE: usize = 7; }\n\
         impl<T> Bits for T {}\n\
         func main() -> i32 { u32::SIZE as i32 + 35 }\n",
    );
    assert_eq!(program.run("primitive-blanket-const"), 42);
}

#[test]
fn two_traits_declaring_the_same_primitive_constant_are_ambiguous() {
    reject(
        "primitive-ambiguous-const",
        "\
         trait Bits { const SIZE: usize; }\n\
         trait Width { const SIZE: usize; }\n\
         impl Bits for u8 { const SIZE: usize = 1; }\n\
         impl Width for u8 { const SIZE: usize = 2; }\n\
         func main() -> i32 { u8::SIZE as i32 }\n",
        "E2028",
        "`SIZE` is declared by more than one trait implemented for `u8`",
    );
}

#[test]
fn an_inherited_default_is_evaluated_for_the_generic_implementation() {
    let program = Program::new(
        "inherited-default",
        "\
         trait Bits { const MAX: u8 = 255; }\n\
         impl<T> Bits for T {}\n\
         func main() -> i32 { <u8 as Bits>::MAX as i32 - 255 + 7 }\n",
    );
    assert_eq!(program.run("inherited-default"), 7);
}

#[test]
fn a_constant_may_read_another_associated_constant() {
    let program = Program::new(
        "constant-reading-constant",
        "\
         trait Bits { const MAX: i32; const TWICE: i32 = Self::MAX * 2; }\n\
         impl Bits for u8 { const MAX: i32 = 21; }\n\
         func main() -> i32 { <u8 as Bits>::TWICE }\n",
    );
    assert_eq!(program.run("constant-reading-constant"), 42);
}

#[test]
fn a_constant_instance_feeds_a_static_initializer() {
    let program = Program::new(
        "constant-in-static",
        "\
         struct Counter { hits: i32 }\n\
         impl Counter { const MAX: i32 = 42; }\n\
         static VALUE: i32 = Counter::MAX;\n\
         func main() -> i32 { VALUE }\n",
    );
    assert_eq!(program.run("constant-in-static"), 42);
}

#[test]
fn an_addressed_constant_is_read_through_its_allocation() {
    // The value lives in one allocation, and reading it back through a reference
    // reaches the same bytes the initializer produced.
    let program = Program::new(
        "addressed-constant",
        "\
         struct Counter { hits: i32 }\n\
         impl Counter { const MAX: i32 = 42; }\n\
         static VALUE: i32 = Counter::MAX;\n\
         const POINTER: *i32 = &VALUE;\n\
         func main() -> i32 { *POINTER }\n",
    );
    assert_eq!(program.run("addressed-constant"), 42);
}

#[test]
fn an_array_constant_is_read_field_by_field() {
    let program = Program::new(
        "array-constant",
        "\
         trait Table { const VALUES: [i32; 3]; }\n\
         impl Table for u8 { const VALUES: [i32; 3] = [1, 2, 3]; }\n\
         func read() -> i32 { let values = <u8 as Table>::VALUES; values[1] }\n\
         func main() -> i32 { read() }\n",
    );
    assert_eq!(program.run("array-constant"), 2);
}

#[test]
fn a_read_without_an_implementation_is_rejected() {
    reject(
        "missing-implementation",
        "\
         trait Bits { const SIZE: usize; }\n\
         struct Counter { hits: i32 }\n\
         func main() -> i32 { <Counter as Bits>::SIZE as i32 }\n",
        "E7009",
        "no implementation of `Bits` for `Counter` provides the associated constant `SIZE`",
    );
}

#[test]
fn a_cycle_between_two_constants_is_rejected() {
    reject(
        "constant-cycle",
        "\
         struct Counter { hits: i32 }\n\
         impl Counter { const A: i32 = Counter::B; const B: i32 = Counter::A; }\n\
         func main() -> i32 { Counter::A }\n",
        "E4038",
        "constant evaluation cycle through associated constant instances: A -> B -> A",
    );
}

#[test]
fn an_initializer_that_never_finishes_is_rejected() {
    reject(
        "initializer-limit",
        "\
         const func down(n: i32) -> i32 { down(n) }\n\
         struct Counter { hits: i32 }\n\
         impl Counter { const VALUE: i32 = down(0); }\n\
         func main() -> i32 { Counter::VALUE }\n",
        "E4009",
        "constant evaluation reached its call-depth limit",
    );
}

#[test]
fn a_read_through_a_trait_object_is_rejected() {
    reject(
        "trait-object-read",
        "\
         trait Limit { const MAX: i32; }\n\
         func read() -> i32 { <dyn Limit as Limit>::MAX }\n",
        "E3143",
        "`MAX` cannot be read through a trait object",
    );
}

#[test]
fn a_constant_cannot_hold_a_function_address() {
    // Function addresses are rejected for every constant, module-scope or
    // associated, so an associated constant follows the same rule.
    reject(
        "function-address-constant",
        "\
         trait Callable { const F: func() -> (); }\n\
         func helper() {}\n\
         impl Callable for u8 { const F: func() -> () = helper; }\n\
         func main() -> i32 { let callback = <u8 as Callable>::F; 0 }\n",
        "E4033",
        "a constant context cannot use a function as a value",
    );
}

#[test]
fn two_checks_of_one_program_produce_the_same_diagnostics() {
    let program = Program::new(
        "deterministic-diagnostics",
        "\
         struct Counter { hits: i32 }\n\
         impl Counter { const A: i32 = Counter::B; const B: i32 = Counter::A; }\n\
         func main() -> i32 { Counter::A }\n",
    );
    assert_eq!(
        program.diagnostics(),
        program.diagnostics(),
        "the same program reports the same diagnostics in the same order"
    );
}
