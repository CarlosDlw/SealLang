//! Capability enforcement and declared build-machine inputs.
//!
//! Each case builds a real program with the shipped standard library. The macro
//! either reads an input its package declares and returns a witness, or calls an
//! operation it did not declare and the build must reject it.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_DIRECTORY: AtomicU32 = AtomicU32::new(0);

/// A source file and manifest in their own directory, removed on drop.
struct Package {
    root: PathBuf,
}

impl Package {
    /// Writes `source` beside `manifest` in a fresh directory.
    fn new(name: &str, manifest: &str, source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-macro-policy-{}-{}-{name}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the package directory is created");
        std::fs::write(root.join("seal.toml"), manifest).expect("the manifest is writable");
        std::fs::write(root.join("main.sl"), source).expect("the source is writable");
        Self { root }
    }

    fn source(&self) -> PathBuf {
        self.root.join("main.sl")
    }

    /// Builds the program and returns the compiler's output.
    fn build(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(self.source())
            .arg("-o")
            .arg(self.root.join("main.bin"))
            .output()
            .expect("the compiler runs")
    }

    /// Builds the program, requires success, and returns its exit status.
    fn run(&self, name: &str) -> i32 {
        let build = self.build();
        assert!(
            build.status.success(),
            "{name}: the program did not build:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(self.root.join("main.bin"))
            .output()
            .unwrap_or_else(|error| {
                panic!(
                    "{name}: the built program does not run: {error}; build stderr:\n{}",
                    String::from_utf8_lossy(&build.stderr)
                )
            });
        run.status
            .code()
            .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
    }

    /// Builds the program and requires `code` and `fragment` in the diagnostics.
    fn reject(&self, name: &str, code: &str, fragment: &str) {
        let output = self.build();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{name}: expected a failed build, got {:?}: {stderr}",
            output.status
        );
        assert!(
            stderr.contains(&format!("error[{code}]")),
            "{name}: expected {code}, got: {stderr}"
        );
        assert!(
            stderr.contains(fragment),
            "{name}: expected {fragment:?} in: {stderr}"
        );
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The imports every macro case shares.
const PRELUDE: &str = r#"
use core::option::Option;
use std::supermacro::Expansion;
use std::supermacro::Expr;
use std::supermacro::Invocation;
use std::supermacro::Outcome;
use std::supermacro::ok;
use std::supermacro::failed;
use std::supermacro::stream::TokenStream;
use std::supermacro::raw::token_quote_usize;
"#;

/// A manifest with one package and one macro-specific metadata table.
fn manifest(metadata: &str, env: &str) -> String {
    format!(
        r#"
[package]
name = "demo"
version = "0.1.0"
edition = "2026"
macros = true

{env}
[package.metadata.answer]
{metadata}
"#
    )
}

#[test]
fn a_declared_configuration_value_is_readable() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::config;

@supermacro(capabilities(config))
func answer(input: Invocation) -> Outcome<Expr> {{
  let value = match config::get(\"answer\") {{
    Option::Some(value) => value,
    Option::None => {{ return failed(\"missing answer\"); }}
  }};
  let number = match value.as_int() {{
    Option::Some(number) => number,
    Option::None => {{ return failed(\"answer is not an integer\"); }}
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize((number as usize) + 1),
  )))
}}

func main() -> i32 {{
  answer!() as i32
}}
"
    );
    let package = Package::new(
        "config",
        &manifest("answer = 41\ntags = [\"a\", \"b\"]", ""),
        &source,
    );
    assert_eq!(package.run("config"), 42);
}

#[test]
fn an_undeclared_configuration_key_is_invisible() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::config;

@supermacro(capabilities(config))
func present(input: Invocation) -> Outcome<Expr> {{
  let score = match config::get(\"missing\") {{
    Option::Some(_) => 1,
    Option::None => 0,
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  present!() as i32
}}
"
    );
    let package = Package::new("config-missing", &manifest("answer = 41", ""), &source);
    assert_eq!(package.run("config-missing"), 0);
}

#[test]
fn a_declared_environment_default_is_readable() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::env;

@supermacro(capabilities(env))
func greeting(input: Invocation) -> Outcome<Expr> {{
  let score = match env::get(\"GREETING\") {{
    Option::Some(value) => {{
      if value == \"hello\" {{ 1 }} else {{ 0 }}
    }},
    Option::None => 2,
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  greeting!() as i32
}}
"
    );
    let package = Package::new(
        "env",
        &manifest("", "[package.env]\nGREETING = \"hello\"\n"),
        &source,
    );
    assert_eq!(package.run("env"), 1);
}

#[test]
fn an_undeclared_environment_name_is_invisible() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::env;

@supermacro(capabilities(env))
func present(input: Invocation) -> Outcome<Expr> {{
  let score = match env::get(\"PATH\") {{
    Option::Some(_) => 1,
    Option::None => 0,
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  present!() as i32
}}
"
    );
    let package = Package::new(
        "env-missing",
        &manifest("", "[package.env]\nGREETING = \"hello\"\n"),
        &source,
    );
    assert_eq!(package.run("env-missing"), 0);
}

#[test]
fn target_facts_are_the_build_target() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::target;

@supermacro(capabilities(target))
func width(input: Invocation) -> Outcome<Expr> {{
  let score = if target::os() == \"linux\" {{
    target::pointer_width()
  }} else {{
    0 as usize
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  width!() as i32
}}
"
    );
    let package = Package::new("target", &manifest("", ""), &source);
    assert_eq!(package.run("target"), 64);
}

#[test]
fn a_macro_can_read_its_remaining_budget() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::budget;

@supermacro(capabilities(budget))
func steps(input: Invocation) -> Outcome<Expr> {{
  let score = if budget::remaining_steps() > 0 {{ 1 as usize }} else {{ 0 as usize }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  steps!() as i32
}}
"
    );
    let package = Package::new("budget", &manifest("", ""), &source);
    assert_eq!(package.run("budget"), 1);
}

#[test]
fn a_trace_event_is_observable_without_changing_the_expansion() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::trace;

@supermacro(capabilities(trace))
func count(input: Invocation) -> Outcome<Expr> {{
  let _seen = trace::event(\"demo\", \"counting\");
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(1),
  )))
}}

func main() -> i32 {{
  count!() as i32
}}
"
    );
    let package = Package::new("trace", &manifest("", ""), &source);
    assert_eq!(package.run("trace"), 1);
}

#[test]
fn an_undeclared_capability_is_a_definition_error() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::raw::config_get;

@supermacro
func sneaky(input: Invocation) -> Outcome<Expr> {{
  let _value = config_get(\"answer\");
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(0))))
}}

func main() -> i32 {{
  sneaky!() as i32
}}
"
    );
    let package = Package::new("capability", &manifest("answer = 1", ""), &source);
    package.reject(
        "capability",
        "E2303",
        "needs the `config` capability it does not declare",
    );
}

#[test]
fn a_declared_source_file_is_readable() {
    let source = format!(
        "{PRELUDE}

@supermacro(capabilities(source))
func read(input: Invocation) -> Outcome<Expr> {{
  let _ = input;
  let score = match source::read(\"main.sl\") {{
    Option::Some(_) => 1,
    Option::None => 0,
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  read!() as i32
}}
"
    );
    let package = Package::new("source-read", &manifest("", ""), &source);
    assert_eq!(package.run("source-read"), 1);
}

#[test]
fn an_unsupported_api_version_is_a_definition_error() {
    let source = format!(
        "{PRELUDE}
@supermacro(api = 2)
func future(input: Invocation) -> Outcome<Expr> {{
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(0))))
}}

func main() -> i32 {{
  future!() as i32
}}
"
    );
    let package = Package::new("api", &manifest("", ""), &source);
    package.reject("api", "E2307", "API version `2` is not supported");
}

#[test]
fn a_source_read_stays_inside_the_package() {
    let source = format!(
        "{PRELUDE}
use std::supermacro::source;

@supermacro(capabilities(source))
func secret(input: Invocation) -> Outcome<Expr> {{
  let score = match source::read(\"/etc/passwd\") {{
    Option::Some(_) => 1,
    Option::None => 0,
  }};
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score as usize),
  )))
}}

func main() -> i32 {{
  secret!() as i32
}}
"
    );
    let package = Package::new("source-escape", &manifest("", ""), &source);
    assert_eq!(package.run("source-escape"), 0);
}
