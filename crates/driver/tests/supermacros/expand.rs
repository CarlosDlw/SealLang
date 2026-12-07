//! Programmatic expansion: resolving a macro, reading its facts, and running it.
//!
//! Each case is a real program against the shipped standard library. A case that
//! produces a value runs the program and pins its exit status; a refused case
//! pins the diagnostic code and the words that make it recognizable.

use super::derive::{PRELUDE, refused, rejects, runs};

/// The imports a programmatic expansion case adds to the shared prelude.
const EXPAND_PRELUDE: &str = "\
use std::supermacro::AttributeInput;
use std::supermacro::Decl;
use std::supermacro::Def;
use std::supermacro::Expr;
use std::supermacro::Invocation;
use std::supermacro::Path;
use std::supermacro::decl_of;
use std::supermacro::expand;
use std::supermacro::macro_info;
use std::supermacro::raw::token_empty;
use std::supermacro::resolve_macro;
";

/// A bang macro that returns its invocation unchanged.
const DUP: &str = r#"
@supermacro
func dup(input: Invocation) -> Outcome<Expr> {
  ok(Expansion::of(input.tokens()))
}
"#;

/// A bang macro that resolves its first token and expands it with `1`.
fn forwarding(arguments: &str) -> String {
    format!(
        r#"
@supermacro
func forward(input: Invocation) -> Outcome<Expr> {{
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {{
    Result::Ok(target) => target,
    Result::Err(error) => {{
      return failed(error.message());
    }}
  }};
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("{arguments}"),
    Option::None,
  );
  match attempt {{
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => failed(error.message()),
  }}
}}
"#
    )
}

/// Composes a case from the shared imports, `definitions`, and `body`.
fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{EXPAND_PRELUDE}{definitions}{body}")
}

#[test]
fn a_forwarded_macro_runs_with_the_given_arguments() {
    let source = case(
        &format!("{DUP}{}", forwarding("21")),
        r#"
public func main() -> i32 {
  forward!(dup) as i32
}
"#,
    );
    assert_eq!(runs("expand-forward", &source), 21);
}

#[test]
fn a_declarative_macro_runs_on_its_own_engine() {
    let source = case(
        r#"
macro doubled -> expr { ($value:expr) => $value * 2 }

@supermacro
func forward(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let facts = match macro_info(target) {
    Result::Ok(facts) => facts,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  if !facts.engine().is_declarative() {
    return failed("the declarative macro was not recognized");
  }
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("21"),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => failed(error.message()),
  }
}
"#,
        r#"
public func main() -> i32 {
  forward!(doubled) as i32
}
"#,
    );
    assert_eq!(runs("expand-declarative", &source), 42);
}

#[test]
fn the_facts_describe_the_declaration() {
    let source = case(
        r#"
@supermacro(form = derive, capabilities(emit), helper(skip))
func marked(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro
func inspect(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let facts = match macro_info(target) {
    Result::Ok(facts) => facts,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  if facts.name() != "marked" {
    return failed("the facts name the wrong macro");
  }
  if facts.engine().is_declarative() {
    return failed("the engine is wrong");
  }
  if facts.form().name() != "derive" {
    return failed("the form is wrong");
  }
  if facts.mode().name() != "Items" {
    return failed("the mode is wrong");
  }
  if facts.api() != 1 {
    return failed("the API version is wrong");
  }
  if facts.helper_len() != 1 || facts.helper(0) != "skip" {
    return failed("the helper list is wrong");
  }
  if facts.span() == 0 {
    return failed("the declaration has no span");
  }
  ok(Expansion::of(quote_text("7")))
}
"#,
        r#"
@derive(marked)
struct User {
  id: u64,
}

public func main() -> i32 {
  inspect!(marked) as i32
}
"#,
    );
    assert_eq!(runs("expand-facts", &source), 7);
}

#[test]
fn an_unknown_name_is_refused_as_not_found() {
    let source = case(
        r#"
@supermacro
func forward(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  match resolve_macro(path) {
    Result::Ok(_) => ok(Expansion::of(quote_text("1"))),
    Result::Err(error) => failed(error.message()),
  }
}
"#,
        r#"
public func main() -> i32 {
  forward!(absent) as i32
}
"#,
    );
    let stderr = refused("expand-not-found", &source);
    assert!(
        stderr.contains("does not name a macro"),
        "the refusal is the resolver's message: {stderr}"
    );
}

#[test]
fn an_expand_cycle_is_e2315() {
    let source = case(
        r#"
@supermacro
func looping(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    input.tokens(),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => failed(error.message()),
  }
}
"#,
        r#"
public func main() -> i32 {
  looping!(looping) as i32
}
"#,
    );
    rejects("expand-cycle", &source, "E2315", "expands to itself");
}

#[test]
fn a_missing_attachment_is_e2316() {
    let source = case(
        r#"
@supermacro(form = derive, capabilities(emit))
func marked(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro
func forward(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("1"),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => failed(error.message()),
  }
}
"#,
        r#"
@derive(marked)
struct User {
  id: u64,
}

public func main() -> i32 {
  forward!(marked) as i32
}
"#,
    );
    rejects(
        "expand-form",
        &source,
        "E2316",
        "`marked` is declared with the `derive` form",
    );
}

#[test]
fn an_attribute_forwards_the_target_to_a_derive() {
    let source = case(
        r#"
@supermacro(form = derive, capabilities(emit))
func add_probe(input: DeriveInput) -> Outcome<Items> {
  let fields = input.target().fields().len();
  if fields != 1 {
    return failed("the derive did not see the forwarded target");
  }
  if input.target().name().text() != "User" {
    return ok(Expansion::of(TokenStream::from_handle(token_empty())));
  }
  let builder = ImplBuilder::new(quote_text("User"));
  let _ = builder.self_type(quote_text("User"));
  let _ = builder.item(quote_text(
    "func probe(self: *User) -> i32 { 5 }",
  ));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(_) => {
      return failed("the impl builder refused the output");
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@supermacro(form = attribute, capabilities(emit))
func via(input: AttributeInput) -> Outcome<Items> {
  let arguments = input.arguments();
  let path = Path::of(arguments, arguments.at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attachment = decl_of(input.target());
  let empty = TokenStream::from_handle(token_empty());
  let attempt: Result<Expansion<Items>, ExpandError> = expand(
    target,
    empty,
    Option::Some(attachment),
  );
  let produced = match attempt {
    Result::Ok(produced) => produced,
    Result::Err(error) => {
      match error.diagnostics() {
        Option::Some(list) => {
          let mut index: usize = 0;
          while index < list.len() {
            match list.at(index) {
              Option::Some(diagnostic) => diagnostic.emit(),
              Option::None => {}
            }
            index = index + 1;
          }
        }
        Option::None => {}
      }
      return failed(error.message());
    }
  };
  let list = items();
  let _ = list.push(attachment);
  let generated = Decl::from_tokens(produced.tokens());
  if !generated.is_known() {
    return failed("the generated tokens are not one declaration");
  }
  if !list.push(generated) {
    return failed("the list refused the generated declaration");
  }
  ok(Expansion::of(list.to_tokens()))
}
"#,
        r#"
@derive(add_probe)
struct Placeholder {
  a: u64,
}

@via(add_probe)
struct User {
  id: u64,
}

public func main() -> i32 {
  let user = User { id: 1 };
  user.probe()
}
"#,
    );
    assert_eq!(runs("expand-attachment", &source), 5);
}

#[test]
fn a_nested_run_answers_type_queries() {
    let source = case(
        r#"
@supermacro
func sized(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  match Def::resolve(quote_text("Marker")) {
    Result::Ok(def) => {
      if def.name() != "Marker" {
        return failed("the query answered the wrong definition");
      }
    }
    Result::Err(error) => {
      return failed(error.message());
    }
  }
  ok(Expansion::of(quote_text("6")))
}

@supermacro
func forward(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("0"),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => {
      match error.diagnostics() {
        Option::Some(list) => {
          let mut index: usize = 0;
          while index < list.len() {
            match list.at(index) {
              Option::Some(diagnostic) => diagnostic.emit(),
              Option::None => {}
            }
            index = index + 1;
          }
        }
        Option::None => {}
      }
      failed(error.message())
    }
  }
}
"#,
        r#"
public struct Marker {
  a: u64,
}

public func main() -> i32 {
  forward!(sized) as i32
}
"#,
    );
    assert_eq!(runs("expand-queries", &source), 6);
}

#[test]
fn a_chain_that_outgrows_its_depth_is_e2326() {
    let mut call = String::from("descend!(descend");
    for _ in 0..300 {
        call.push_str(", 1");
    }
    call.push(')');
    let source = case(
        r#"
@supermacro
func descend(input: Invocation) -> Outcome<Expr> {
  let length = input.tokens().len();
  if length <= 2 {
    return ok(Expansion::of(quote_text("1")));
  }
  let path = Path::of(input.tokens().at(0).to_stream(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let name = token_slice(input.tokens().handle(), 0, 1);
  let values = token_slice(input.tokens().handle(), 2, length);
  let rest = token_concat(name, values);
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    TokenStream::from_handle(rest),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => {
      match error.diagnostics() {
        Option::Some(list) => {
          let mut index: usize = 0;
          while index < list.len() {
            match list.at(index) {
              Option::Some(diagnostic) => diagnostic.emit(),
              Option::None => {}
            }
            index = index + 1;
          }
        }
        Option::None => {}
      }
      failed(error.message())
    }
  }
}
"#,
        &format!("\npublic func main() -> i32 {{\n  {call} as i32\n}}\n"),
    );
    rejects(
        "expand-depth",
        &source,
        "E2326",
        "expansion depth limit of 128",
    );
}

#[test]
fn a_failed_callee_reports_its_diagnostics() {
    let source = case(
        r#"
@supermacro
func refuses(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::Failed(refusal("the callee said no"))
}

@supermacro
func forward(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("1"),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => {
      match error.diagnostics() {
        Option::Some(list) => {
          if list.len() != 1 {
            return failed("the failure did not carry one diagnostic");
          }
          let diagnostic = match list.at(0) {
            Option::Some(diagnostic) => diagnostic,
            Option::None => {
              return failed("the failure carried no diagnostic");
            }
          };
          diagnostic.emit();
        }
        Option::None => {}
      }
      failed(error.message())
    }
  }
}
"#,
        r#"
public func main() -> i32 {
  forward!(refuses) as i32
}
"#,
    );
    let stderr = refused("expand-diagnostics", &source);
    assert!(
        stderr.contains("the callee said no"),
        "the callee's diagnostic is forwarded: {stderr}"
    );
}
