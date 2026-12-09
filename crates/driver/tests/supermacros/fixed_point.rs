//! The fixed point with both item engines.
//!
//! These tests run the real driver. A host call and a declarative call share
//! one round loop, one source order, and one set of limits; the generated
//! declarations are observed by compiling and running the program, and a
//! diagnostic pins the order when two units define the same name.

use std::process::Command;

use super::{Program, SourceFile, bang, reject};

/// Builds and runs a host fixture, returning its exit status.
fn run(name: &str, body: &str) -> i32 {
    Program::new(name, &bang(body)).run(name)
}

/// Returns the `expand --json` document for a fixture.
fn expand_json(file: &SourceFile) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("expand")
        .arg("--json")
        .arg(file.path())
        .output()
        .expect("the compiler runs");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the document is UTF-8")
}

#[test]
fn a_host_item_macro_adds_one_unit() {
    let body = r#"
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

make!(func generated() -> u64 { 7 });

public func main() -> i32 { generated() as i32 }
"#;
    assert_eq!(run("host-item-one-unit", body), 7);
}

#[test]
fn a_host_macro_generating_a_declarative_call_expands_it() {
    let body = r#"
macro inner -> item { ($($tokens:tt)*) => { $($tokens)* } }

@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let tokens = input.tokens().handle();
    let args = token_group(tokens);
    Outcome::Ok(Expansion { stream: token_concat(token_lex("inner!"), args) })
}

make!(func generated() -> u64 { 7 });

public func main() -> i32 { generated() as i32 }
"#;
    assert_eq!(run("host-generates-declarative", body), 7);
}

#[test]
fn a_declarative_macro_generating_a_host_call_expands_it() {
    let body = r#"
@supermacro
func host(input: Invocation) -> Outcome<Item> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

macro outer -> item { ($($tokens:tt)*) => { host!($($tokens)*) } }

outer!(func generated() -> u64 { 7 });

public func main() -> i32 { generated() as i32 }
"#;
    assert_eq!(run("declarative-generates-host", body), 7);
}

#[test]
fn a_round_that_adds_nothing_ends_the_loop() {
    let body = r#"
@supermacro
func nothing(input: Invocation) -> Outcome<Items> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_empty() })
}

nothing!();

public func main() -> i32 { 0 }
"#;
    assert_eq!(run("empty-item-round", body), 0);
}

#[test]
fn sixty_four_rounds_is_e2226() {
    let body = r#"
@supermacro
func grow(input: Invocation) -> Outcome<Item> {
    let old = input.tokens().handle();
    let args = token_group(token_concat(token_lex("_"), token_slice(old, 0, token_len(old))));
    Outcome::Ok(Expansion { stream: token_concat(token_lex("grow!"), args) })
}

grow!();
"#;
    reject(
        "item-round-limit",
        &bang(body),
        "E2226",
        "did not settle after 64 rounds",
    );
}

#[test]
fn sixty_four_item_rounds_are_allowed() {
    // Each round appends one `_` to the arguments and stops at the sixty-third,
    // so the whole chain settles on the sixty-fourth round: the last round the
    // limit allows.
    let body = r#"
@supermacro
func grow(input: Invocation) -> Outcome<Items> {
    let old = input.tokens().handle();
    let args = token_group(token_concat(token_lex("_"), token_slice(old, 0, token_len(old))));
    let mut stream = token_empty();
    if token_len(old) < 63 {
        stream = token_concat(token_lex("grow!"), args);
    }
    Outcome::Ok(Expansion { stream: stream })
}

grow!();
"#;
    let file = SourceFile::new("item-rounds-allowed", &bang(body));
    let document = expand_json(&file);
    assert_eq!(
        document.matches("\"kind\": \"supermacro\"").count(),
        64,
        "sixty-four rounds settle without E2226: {document}"
    );
}

#[test]
fn item_order_is_stable_across_rounds() {
    let body = r#"
macro decl -> item { ($name:ident) => { func $name() -> u64 { 1 } } }

@supermacro
func make(input: Invocation) -> Outcome<Items> {
    let args = token_group(input.tokens().handle());
    Outcome::Ok(Expansion { stream: token_concat(token_lex("decl!"), args) })
}

make!(first);
decl!(second);

public func main() -> i32 { (first() + second()) as i32 }
"#;
    let file = SourceFile::new("item-order-rounds", &bang(body));
    let first = expand_json(&file);
    let second = expand_json(&file);
    assert_eq!(first, second, "the same rounds print the same document");
    // The document carries the standard library's own declarative expansions
    // too, so each count names the macros this case wrote.
    let document: serde_json::Value = serde_json::from_str(&first).expect("one JSON document");
    let records = document["records"].as_array().expect("records is an array");
    let supermacros = records
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .count();
    assert_eq!(supermacros, 1, "the host call has one record: {first}");
    let declared = records
        .iter()
        .filter(|record| record["kind"] == "declarative" && record["macro"] == "decl")
        .count();
    assert_eq!(declared, 2, "both declarative calls have records: {first}");
}

#[test]
fn an_unknown_item_macro_is_e2220() {
    let body = r#"
@supermacro
func nothing(input: Invocation) -> Outcome<Items> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_empty() })
}

missing!();
nothing!();
"#;
    reject("item-unknown", &bang(body), "E2220", "missing");
}

#[test]
fn a_host_item_self_call_is_e2226() {
    let body = r#"
@supermacro
func make(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex("make!();") })
}

make!();
"#;
    reject("item-self-cycle", &bang(body), "E2226", "make -> make");
}

#[test]
fn a_host_item_call_chain_is_e2226() {
    let body = r#"
@supermacro
func first(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex("second!();") })
}

@supermacro
func second(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex("first!();") })
}

first!();
"#;
    reject(
        "item-call-chain",
        &bang(body),
        "E2226",
        "first -> second -> first",
    );
}

#[test]
fn a_generated_macro_is_callable_in_the_next_round() {
    let body = r#"
@supermacro
func make(input: Invocation) -> Outcome<Items> {
    let args = token_group(input.tokens().handle());
    let definition =
        token_lex("macro inner -> item { ($name:ident) => { func $name() -> u64 { 7 } } } inner!");
    Outcome::Ok(Expansion { stream: token_concat(definition, args) })
}

make!(generated);

public func main() -> i32 { generated() as i32 }
"#;
    assert_eq!(run("generated-macro-next-round", body), 7);
}

#[test]
fn a_host_item_call_inside_a_host_unit_uses_the_parent_chain() {
    let body = r#"
@supermacro
func outer(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex("inner!();") })
}

@supermacro
func inner(input: Invocation) -> Outcome<Item> {
    let _ = input;
    Outcome::Ok(Expansion { stream: token_lex("outer!();") })
}

outer!();
"#;
    reject(
        "item-parent-chain",
        &bang(body),
        "E2226",
        "outer -> inner -> outer",
    );
}

#[test]
fn a_deferred_host_call_resolves_when_its_macro_appears() {
    let body = r#"
macro outer -> item { ($($tokens:tt)*) => { host!($($tokens)*) } }

outer!(func generated() -> u64 { 7 });

@supermacro
func host(input: Invocation) -> Outcome<Item> {
    Outcome::Ok(Expansion { stream: input.tokens().handle() })
}

public func main() -> i32 { generated() as i32 }
"#;
    assert_eq!(run("deferred-host-call", body), 7);
}

#[test]
fn two_engines_append_in_source_order() {
    let body = r#"
macro decl -> item { ($name:ident) => { func $name() -> u64 { 1 } } }

@supermacro
func host(input: Invocation) -> Outcome<Item> {
    let args = input.tokens().handle();
    let body = token_lex("() -> u64 { 2 }");
    Outcome::Ok(Expansion { stream: token_concat(token_lex("func"), token_concat(args, body)) })
}

host!(same);
decl!(same);

public func main() -> i32 { same() as i32 }
"#;
    let source = bang(body);
    let file = SourceFile::new("engines-source-order", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the name is duplicated: {stderr}"
    );
    let host_line = source
        .lines()
        .position(|line| line == "host!(same);")
        .expect("the fixture has the host call")
        + 1;
    let decl_line = source
        .lines()
        .position(|line| line == "decl!(same);")
        .expect("the fixture has the declarative call")
        + 1;
    let host = format!("{}:{host_line}:7", file.path().display());
    let decl = format!("{}:{decl_line}:7", file.path().display());
    assert!(
        stderr.contains(&format!("--> {decl}")) && stderr.contains(&format!("--> {host}")),
        "the later call is the duplicate and the earlier one is first: {stderr}"
    );
    assert!(
        stderr.find(&decl) < stderr.find(&host),
        "the duplicate is reported at the second source call: {stderr}"
    );
}
