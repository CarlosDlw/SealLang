//! Resolved type queries from a macro body.
//!
//! Each case compiles a real program carrying the shipped standard library, so
//! the query, the boundary, and the pass that answers it are exercised together.
//! The macro reads a written type, asks the compiler what it means and what its
//! layout is, and emits the answer.

mod support;

use support::SourceFile;

/// Compiles a program and requires success with no diagnostics.
fn compiles(name: &str, source: &str) {
    let file = SourceFile::new(name, source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{name}: the driver rejected a valid program:\n{stderr}"
    );
    assert!(
        stderr.is_empty(),
        "{name}: unexpected diagnostic:\n{stderr}"
    );
}

/// A macro that expands to the size of the type the caller wrote.
const SIZE_OF: &str = "\
use core::option::Option;
use core::result::Result;
use std::supermacro::Invocation;
use std::supermacro::Expansion;
use std::supermacro::Expr;
use std::supermacro::Outcome;
use std::supermacro::TyView;
use std::supermacro::failed;
use std::supermacro::ok;
use std::supermacro::raw::token_quote_usize;
use std::supermacro::stream::TokenStream;
use std::supermacro::syntax::Node;

@supermacro
func size_of(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  match view.resolved() {
    Result::Ok(ty) => match ty.layout() {
      Option::Some(layout) => ok(Expansion::of(TokenStream::from_handle(
        token_quote_usize(layout.size()),
      ))),
      Option::None => failed(\"the type has no layout\"),
    },
    Result::Err(error) => failed(error.message()),
  }
}

";

#[test]
fn a_resolved_type_reports_its_layout() {
    let source = format!(
        "{SIZE_OF}
func main() -> i32 {{
  let integer = size_of!(i32);
  let pair = size_of!((i32, i32));
  (integer + pair) as i32
}}
"
    );
    compiles("resolved-layout", &source);
}

#[test]
fn a_resolved_pointer_uses_the_target_width() {
    let source = format!(
        "{SIZE_OF}
func main() -> i32 {{
  size_of!(*raw i32) as i32
}}
"
    );
    compiles("resolved-pointer", &source);
}

#[test]
fn a_resolved_type_can_be_written_back() {
    let source = "\
use core::result::Result;
use std::supermacro::Invocation;
use std::supermacro::Expansion;
use std::supermacro::Outcome;
use std::supermacro::TyView;
use std::supermacro::failed;
use std::supermacro::ok;
use std::supermacro::syntax::Node;
use std::supermacro::Ty;

@supermacro
func keep(input: Invocation) -> Outcome<Ty> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  match view.resolved() {
    Result::Ok(ty) => ok(Expansion::of(ty.to_stream())),
    Result::Err(error) => failed(error.message()),
  }
}

struct Pair {
  left: i32,
  right: i32,
}

func main() -> i32 {
  let value: keep!(Pair) = Pair { left: 20, right: 22 };
  value.left + value.right
}
";
    compiles("resolved-round-trip", source);
}

#[test]
fn an_unresolved_name_is_reported_by_the_macro() {
    let file = SourceFile::new(
        "resolved-unknown",
        "\
use core::result::Result;
use std::supermacro::Invocation;
use std::supermacro::Expansion;
use std::supermacro::Expr;
use std::supermacro::Outcome;
use std::supermacro::TyView;
use std::supermacro::failed;
use std::supermacro::syntax::Node;

@supermacro
func name_of(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  match view.resolved() {
    Result::Ok(ty) => failed(ty.name()),
    Result::Err(error) => failed(error.message()),
  }
}

func main() -> i32 {
  let value = name_of!(Missing);
  value
}
",
    );
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "an unresolved type was accepted:\n{stderr}"
    );
    assert_eq!(
        stderr.matches("\nerror").count(),
        1,
        "expected exactly one diagnostic, got:\n{stderr}"
    );
    assert!(
        stderr.contains("Missing"),
        "the diagnostic does not name the missing type:\n{stderr}"
    );
}
