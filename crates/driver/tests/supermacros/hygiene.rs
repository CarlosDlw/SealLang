//! Hygiene at the boundary: making a name visible to the caller, beside the
//! macro, or nowhere else.
//!
//! A macro that builds a name chooses where it resolves by choosing its context.
//! Each case runs the real compiler against the shipped standard library, so the
//! test observes what a user sees: a program that builds and prints the caller's
//! value, a program that cannot see a private name, or a diagnostic that refuses
//! a join across definition sites.

use super::derive::{PRELUDE, rejects, runs};

/// The imports a context case adds to the shared prelude.
const CONTEXT_PRELUDE: &str = "\
use std::supermacro::Expr;
use std::supermacro::Invocation;
use std::supermacro::token_context;
use std::supermacro::call_ident;
use std::supermacro::context_call_site;
use std::supermacro::context_fresh;
use std::supermacro::ident_with;
use std::supermacro::context_def_site;
use std::supermacro::context_join;
use std::supermacro::def_ident;
use std::supermacro::fresh_ident;
";

/// A macro returning one name in the context its `make` call chooses.
fn named(make: &str, name: &str) -> String {
    format!(
        r#"
@supermacro
func named(input: Invocation) -> Outcome<Expr> {{
  let _ = input;
  let name = {make}("{name}", 0);
  let expansion: Expansion<Expr> = Expansion::of(TokenStream::of(name.to_token()));
  ok(expansion)
}}
"#
    )
}

fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{CONTEXT_PRELUDE}{definitions}{body}")
}

#[test]
fn a_call_site_name_sees_the_caller_binding() {
    let source = case(
        &named("call_ident", "value"),
        r#"
public func main() -> i32 {
  let value = 7;
  named!() as i32
}
"#,
    );
    assert_eq!(runs("context-call-site", &source), 7);
}

#[test]
fn a_definition_site_name_is_private_to_the_expansion() {
    let source = case(
        &named("def_ident", "value"),
        r#"
public func main() -> i32 {
  let value = 7;
  named!() as i32
}
"#,
    );
    rejects("context-def-site", &source, "E2002", "cannot find `value`");
}

#[test]
fn a_fresh_name_is_private_to_the_invocation() {
    let source = case(
        &named("fresh_ident", "value"),
        r#"
public func main() -> i32 {
  let value = 7;
  named!() as i32
}
"#,
    );
    rejects("context-fresh", &source, "E2002", "cannot find `value`");
}

#[test]
fn a_wider_context_sees_a_marked_generated_name() {
    let source = case(
        r#"
@supermacro
func mark(input: Invocation) -> Outcome<Items> {
  let _ = input;
  let quote = quote_text("seed");
  let invocation = token_context(quote.at(0));
  let wider = context_join(invocation, context_fresh());
  let reference = ident_with("generated", wider, 0).to_stream();
  let declaration = quote_text("func generated() -> i32 { 7 } func ");
  let caller = quote_join(
    quote_join(quote_join(declaration, call_ident("run", 0).to_stream()), quote_text("() -> i32 { ")),
    quote_join(reference, quote_text("() }")),
  );
  let expansion: Expansion<Items> = Expansion::of(caller);
  ok(expansion)
}
mark!();
"#,
        r#"
public func main() -> i32 {
  run()
}
"#,
    );
    assert_eq!(runs("context-marked-name", &source), 7);
}

#[test]
fn a_joined_reference_with_two_bindings_is_e2341() {
    let source = case(
        r#"
@supermacro
func ambiguous(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let first = context_fresh();
  let second = context_fresh();
  let both = context_join(first, second);
  let first_name = ident_with("x", first, 0).to_stream();
  let second_name = ident_with("x", second, 0).to_stream();
  let joined_name = ident_with("x", both, 0).to_stream();
  let body = quote_join(
    quote_join(
      quote_join(
        quote_join(
          quote_join(quote_join(quote_text("{ let "), first_name), quote_text(" = 1; let ")),
          second_name,
        ),
        quote_text(" = 2; "),
      ),
      joined_name,
    ),
    quote_text(" }"),
  );
  let expansion: Expansion<Expr> = Expansion::of(body);
  ok(expansion)
}
"#,
        r#"
public func main() -> i32 {
  ambiguous!() as i32
}
"#,
    );
    rejects(
        "context-ambiguous",
        &source,
        "E2341",
        "could name either binding",
    );
}

#[test]
fn joining_the_call_site_and_the_definition_site_is_e2342() {
    let source = case(
        r#"
@supermacro
func bad(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let joined = context_join(context_call_site(), context_def_site());
  let _ = joined;
  let expansion: Expansion<Expr> = Expansion::of(quote_text("0"));
  ok(expansion)
}
"#,
        r#"
public func main() -> i32 {
  bad!() as i32
}
"#,
    );
    rejects(
        "context-foreign-join",
        &source,
        "E2342",
        "cannot join contexts from different definition sites",
    );
}

#[test]
fn a_nested_call_keeps_the_invocations_own_names() {
    // `outer!` binds a private name and calls `inner!` with it. Both calls pass
    // the same text at the same quoted site, so only the context tells the two
    // invocations apart: a reuse that compared the spelling alone would hand the
    // second invocation the first one's name, which is private to the first
    // (`E2002`). The program answers 14 only when each expansion sees its own.
    let source = case(
        r#"
@supermacro
func inner(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

@supermacro
func outer(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let temp = fresh_ident("__temp", 0);
  let mut body = quote_text("{ let ");
  body = quote_join(body, temp.to_stream());
  body = quote_join(body, quote_text(" = 7; inner!("));
  body = quote_join(body, temp.to_stream());
  body = quote_join(body, quote_text(") }"));
  let expansion: Expansion<Expr> = Expansion::of(body);
  ok(expansion)
}
"#,
        r#"
public func first() -> i32 {
  outer!() as i32
}

public func second() -> i32 {
  outer!() as i32
}

public func main() -> i32 {
  first() + second()
}
"#,
    );
    assert_eq!(runs("context-nested-invocation", &source), 14);
}
