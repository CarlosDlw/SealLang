//! Call-site signatures: matching an invocation against the declared shape.
//!
//! Each case is a real program against the shipped standard library. A case that
//! produces a value runs the program and pins its exit status; a refused case
//! pins the diagnostic code, the words that name the parameter and the shape, and
//! - for a call the macro must never see - that the body did not run.

use super::derive::{PRELUDE, rejects, runs};

/// The imports a signature case adds to the shared prelude.
const BANG: &str = "use std::supermacro::Invocation;\nuse std::supermacro::Expr;\n";

/// A macro that declares `signature` and expands to `5` whatever the call says.
///
/// The body ignores its invocation on purpose: a case that must run proves the
/// expansion is reached, and a refused case cannot be explained by anything the
/// body produced.
fn five(signature: &str) -> String {
    format!(
        r#"
@supermacro(signature({signature}))
func five(input: Invocation) -> Outcome<Expr> {{
  let _ = input;
  ok(Expansion::of(quote_text("5")))
}}
"#
    )
}

/// A macro that declares `signature` and expands to a name no scope declares.
///
/// Running it would add the resolver's diagnostic to the call, so a case that
/// reports one error proves the body stayed unentered.
fn leaky(signature: &str) -> String {
    format!(
        r#"
@supermacro(signature({signature}))
func leaky(input: Invocation) -> Outcome<Expr> {{
  let _ = input;
  ok(Expansion::of(quote_text("undefined_name")))
}}
"#
    )
}

/// A macro that declares no signature.
const PLAIN: &str = r#"
@supermacro
func plain(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  ok(Expansion::of(quote_text("5")))
}
"#;

/// Composes a case from the imports, `definitions`, and `body`.
fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{BANG}{definitions}{body}")
}

/// Runs `body` against `definitions` and returns the exit status.
fn value(definitions: &str, name: &str, body: &str) -> i32 {
    runs(name, &case(definitions, body))
}

#[test]
fn a_matching_call_expands() {
    assert_eq!(
        value(
            &five("value: int"),
            "signature-match",
            "public func main() -> i32 { five!(7) as i32 }\n",
        ),
        5
    );
}

#[test]
fn a_repetition_accepts_any_number_of_expressions() {
    assert_eq!(
        value(
            &five("first: int, rest: expr*"),
            "signature-repetition",
            "public func main() -> i32 { five!(1, 2 + 3, other()) as i32 }\n",
        ),
        5,
        "`rest: expr*` takes every expression after the first"
    );
}

#[test]
fn a_repetition_may_take_nothing() {
    assert_eq!(
        value(
            &five("first: int, rest: expr*"),
            "signature-repetition-empty",
            "public func main() -> i32 { five!(1) as i32 }\n",
        ),
        5
    );
}

#[test]
fn an_optional_parameter_may_be_absent_or_written() {
    assert_eq!(
        value(
            &five("message: str, value: int?"),
            "signature-optional-absent",
            "public func main() -> i32 { five!(\"a\") as i32 }\n",
        ),
        5
    );
    assert_eq!(
        value(
            &five("message: str, value: int?"),
            "signature-optional-written",
            "public func main() -> i32 { five!(\"a\", 2) as i32 }\n",
        ),
        5
    );
}

#[test]
fn a_trailing_comma_is_accepted() {
    assert_eq!(
        value(
            &five("value: int"),
            "signature-trailing-comma",
            "public func main() -> i32 { five!(1,) as i32 }\n",
        ),
        5,
        "a trailing comma writes no extra argument"
    );
}

#[test]
fn a_group_is_one_token_tree() {
    assert_eq!(
        value(
            &five("value: tokens, other: tokens"),
            "signature-group",
            "public func main() -> i32 { five!((1, 2), [3]) as i32 }\n",
        ),
        5,
        "a group is one tree, so its inner commas do not split the call"
    );
}

#[test]
fn a_call_without_a_declared_signature_is_unchanged() {
    assert_eq!(
        value(
            PLAIN,
            "signature-absent",
            "public func main() -> i32 { plain!(1, 2, whatever) as i32 }\n",
        ),
        5
    );
}

#[test]
fn a_string_where_an_integer_belongs_is_refused() {
    rejects(
        "signature-kind",
        &case(
            &five("value: int"),
            "public func main() -> i32 { five!(\"x\") as i32 }\n",
        ),
        "E2336",
        "expects one integer literal for `value`, found `\"x\"`",
    );
}

#[test]
fn a_missing_required_argument_is_refused() {
    rejects(
        "signature-missing",
        &case(
            &five("message: str, value: int"),
            "public func main() -> i32 { five!(\"a\") as i32 }\n",
        ),
        "E2336",
        "expects one integer literal for `value`, but the call ends before it",
    );
}

#[test]
fn an_empty_format_argument_has_its_own_message() {
    rejects(
        "signature-format-empty",
        &case(
            &five("message: format?, args: expr*"),
            "public func main() -> i32 { five!(\"{}\", 1,, 2) as i32 }\n",
        ),
        "E2336",
        "a format argument is empty",
    );
}

#[test]
fn an_extra_argument_is_refused() {
    rejects(
        "signature-extra",
        &case(
            &five("value: int"),
            "public func main() -> i32 { five!(1, 2) as i32 }\n",
        ),
        "E2336",
        "has no parameter for `2`",
    );
}

#[test]
fn a_repetition_before_a_required_parameter_stops_where_its_kind_ends() {
    // The repetition could swallow every argument, so the verdict cannot be a
    // greedy walk: only a reachability pass sees that the last argument must be
    // the string the `last` entry declares.
    rejects(
        "signature-repetition-tail",
        &case(
            &five("first: expr*, last: str"),
            "public func main() -> i32 { five!(1, 2) as i32 }\n",
        ),
        "E2336",
        "expects one string literal for `last`",
    );
}

#[test]
fn an_item_position_call_is_checked() {
    let source = r#"
use std::supermacro::Expansion;
use std::supermacro::Invocation;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::items;
use std::supermacro::ok;

@supermacro(signature(name: ident), capabilities(emit))
func named(input: Invocation) -> Outcome<Items> {
  let _ = input;
  let list = items();
  ok(Expansion::of(list.to_tokens()))
}

named!(1)

public func main() -> i32 {
  0
}
"#;
    rejects(
        "signature-item-position",
        source,
        "E2336",
        "expects one identifier for `name`, found `1`",
    );
}

#[test]
fn a_derive_declaration_refuses_a_signature() {
    let source = r#"
use std::supermacro::DeriveInput;
use std::supermacro::Expansion;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::ok;
use std::supermacro::stream::TokenStream;

@supermacro(form = derive, signature(name: ident), capabilities(emit))
func marked(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@derive(marked)
struct User {
  id: u64,
}

public func main() -> i32 {
  0
}
"#;
    rejects(
        "signature-derive",
        source,
        "E2302",
        "a derive macro has no call site for a signature",
    );
}

#[test]
fn a_field_without_a_value_is_refused() {
    rejects(
        "signature-field",
        &case(
            &five("option: field"),
            "public func main() -> i32 { five!(option) as i32 }\n",
        ),
        "E2336",
        "expects a `name = expression` pair for `option`, found `option`",
    );
}

#[test]
fn a_keyword_with_the_wrong_separator_is_refused() {
    rejects(
        "signature-keyword",
        &case(
            &five("option: keyword"),
            "public func main() -> i32 { five!(option = 1) as i32 }\n",
        ),
        "E2336",
        "expects a `label: expression` pair for `option`, found `option = 1`",
    );
}

#[test]
fn a_refused_call_reports_once_and_never_runs_the_body() {
    let output = rejects(
        "signature-not-run",
        &case(
            &leaky("value: int"),
            "public func main() -> i32 { leaky!(\"x\") as i32 }\n",
        ),
        "E2336",
        "expects one integer literal for `value`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("error[").count(),
        1,
        "the body must not run: {stderr}"
    );
    assert!(
        stderr.contains("the declared signature is `value: int`"),
        "the diagnostic repeats the declaration: {stderr}"
    );
    assert!(
        stderr.contains("--> "),
        "the diagnostic points at the call: {stderr}"
    );
}

#[test]
fn an_attribute_call_is_matched_against_its_signature() {
    let source = r#"
use std::supermacro::AttributeInput;
use std::supermacro::Expansion;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::decl_of;
use std::supermacro::items;
use std::supermacro::ok;

@supermacro(form = attribute, signature(first: int), capabilities(emit))
func tagged(input: AttributeInput) -> Outcome<Items> {
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}

@tagged("a")
func main() -> i32 {
  0
}
"#;
    rejects(
        "signature-attribute",
        source,
        "E2336",
        "expects one integer literal for `first`, found `\"a\"`",
    );
}
