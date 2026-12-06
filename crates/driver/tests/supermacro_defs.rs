//! Definition queries from a macro body.
//!
//! Each case compiles and runs a real program carrying the shipped standard
//! library. The macro reads a nominal type, asks the compiler for its definition
//! and members, and the program's exit status is the answer; a wrong count, a
//! wrong order, a lost trait default, or a witness the checker would reject is a
//! failed compilation instead of a passing test.

mod support;

use std::process::Command;

use support::SourceFile;

/// Builds `source` and returns the exit status of the program it produces.
fn runs(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary).output().unwrap_or_else(|error| {
        panic!(
            "{name}: the built program does not run: {error}; build stderr:\n{}",
            String::from_utf8_lossy(&build.stderr)
        )
    });
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

/// Composes a program from the shared imports, helpers, and one case's items.
fn program(body: &str) -> String {
    format!("{PRELUDE}\n{HELPERS}\n{body}")
}

/// Composes a program that needs one extra import before its items.
fn program_with(body: &str, imports: &str) -> String {
    format!("{PRELUDE}\n{imports}\n{HELPERS}\n{body}")
}

/// The imports every case shares.
const PRELUDE: &str = r#"
use core::option::Option;
use core::result::Result;
use std::supermacro::Def;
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
"#;

/// Resolves the invocation's tokens and returns the nominal definition.
///
/// Every case starts the same way, so a case's body is only the question it
/// asks. The error side is the refusal kind, which keeps the helpers from
/// carrying a borrowed message out of a query result.
const HELPERS: &str = r#"
@macro_helper
func def_of_invocation(input: Invocation) -> Result<Def, usize> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  match view.resolved() {
    Result::Ok(ty) => match ty.def() {
      Option::Some(def) => Result::Ok(def),
      Option::None => Result::Err(2),
    },
    Result::Err(error) => Result::Err(error.kind()),
  }
}

@macro_helper
func score_answer(answer: Result<usize, usize>) -> Outcome<Expr> {
  match answer {
    Result::Ok(score) => ok(Expansion::of(TokenStream::from_handle(
      token_quote_usize(score),
    ))),
    Result::Err(_) => failed("the definition query failed"),
  }
}
"#;

#[test]
fn fields_are_in_declaration_order() {
    let source = program(
        r#"
@macro_helper
func field_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let fields = match def.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if fields.len() != 2 {
    return Result::Err(2);
  }
  let first = match fields.at(0) {
    Option::Some(field) => field,
    Option::None => {
      return Result::Err(2);
    }
  };
  let second = match fields.at(1) {
    Option::Some(field) => field,
    Option::None => {
      return Result::Err(2);
    }
  };
  if !first.has_name() || !second.has_name() {
    return Result::Err(2);
  }
  if first.name().as_bytes().len() != 4 {
    return Result::Err(2);
  }
  if second.name().as_bytes().len() != 5 {
    return Result::Err(2);
  }
  let score = fields.len() * 100
    + first.name().as_bytes().len()
    + second.name().as_bytes().len();
  Result::Ok(score)
}

@supermacro
func field_score(input: Invocation) -> Outcome<Expr> {
  score_answer(field_score_of(input))
}

struct Pair {
  left: i32,
  right: i32,
}

func main() -> i32 {
  field_score!(Pair) as i32
}
"#,
    );
    assert_eq!(runs("defs-fields-order", &source), 209);
}

#[test]
fn a_tuple_field_has_no_declared_name() {
    let source = program(
        r#"
@macro_helper
func tuple_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let variants = match def.variants() {
    Result::Ok(variants) => variants,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  let variant = match variants.at(0) {
    Option::Some(variant) => variant,
    Option::None => {
      return Result::Err(2);
    }
  };
  let fields = match variant.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if fields.len() != 2 {
    return Result::Err(2);
  }
  let first = match fields.at(0) {
    Option::Some(field) => field,
    Option::None => {
      return Result::Err(2);
    }
  };
  if first.has_name() {
    return Result::Err(2);
  }
  if first.name().as_bytes().len() != 0 {
    return Result::Err(2);
  }
  match fields.at(2) {
    Option::Some(_) => {
      return Result::Err(2);
    }
    Option::None => {}
  }
  Result::Ok(fields.len() * 10)
}

@supermacro
func tuple_score(input: Invocation) -> Outcome<Expr> {
  score_answer(tuple_score_of(input))
}

enum Tuple {
  Value(i32, bool),
}

func main() -> i32 {
  tuple_score!(Tuple) as i32
}
"#,
    );
    assert_eq!(runs("defs-tuple-field", &source), 20);
}

#[test]
fn variants_are_in_declaration_order_and_expose_their_fields() {
    let source = program(
        r#"
@macro_helper
func variant_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let variants = match def.variants() {
    Result::Ok(variants) => variants,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if variants.len() != 3 {
    return Result::Err(2);
  }
  let unit = match variants.at(0) {
    Option::Some(variant) => variant,
    Option::None => {
      return Result::Err(2);
    }
  };
  let record = match variants.at(2) {
    Option::Some(variant) => variant,
    Option::None => {
      return Result::Err(2);
    }
  };
  let unit_fields = match unit.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  let record_fields = match record.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if unit_fields.len() != 0 {
    return Result::Err(2);
  }
  if record_fields.len() != 1 {
    return Result::Err(2);
  }
  if record.name().as_bytes().len() != 6 {
    return Result::Err(2);
  }
  Result::Ok(variants.len() * 10 + record_fields.len())
}

@supermacro
func variant_score(input: Invocation) -> Outcome<Expr> {
  score_answer(variant_score_of(input))
}

enum Shape {
  Empty,
  Point(i32),
  Circle { radius: f64 },
}

func main() -> i32 {
  variant_score!(Shape) as i32
}
"#,
    );
    assert_eq!(runs("defs-variants", &source), 31);
}

#[test]
fn methods_include_inherent_declarations_and_trait_defaults() {
    let source = program(
        r#"
@macro_helper
func method_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let methods = match def.methods() {
    Result::Ok(methods) => methods,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if methods.len() != 4 {
    return Result::Err(2);
  }
  let mut functions: usize = 0;
  let mut index: usize = 0;
  while index < methods.len() {
    let method = match methods.at(index) {
      Option::Some(method) => method,
      Option::None => {
        return Result::Err(2);
      }
    };
    if method.kind().tag() != 4 {
      return Result::Err(2);
    }
    functions += 1;
    index += 1;
  }
  Result::Ok(methods.len() * 10 + functions)
}

@supermacro
func method_score(input: Invocation) -> Outcome<Expr> {
  score_answer(method_score_of(input))
}

trait Label {
  func label(self: *Self) -> i32;
  func fallback(self: *Self) -> i32 { 7 }
}

struct Counter {
  value: i32,
}

impl Counter {
  func new(value: i32) -> Counter { Counter { value: value } }
  func bump(self: *Counter) -> i32 { (*self).value + 1 }
}

impl Label for Counter {
  func label(self: *Counter) -> i32 { (*self).value }
}

func main() -> i32 {
  method_score!(Counter) as i32
}
"#,
    );
    assert_eq!(runs("defs-methods", &source), 44);
}

#[test]
fn implements_answers_declared_and_generic_traits() {
    let source = program(
        r#"
@supermacro
func implementation_score(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let marker = match ty.implements(quote!(Marker)) {
    Result::Ok(value) => value,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let missing = match ty.implements(quote!(MissingTrait)) {
    Result::Ok(value) => value,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let integer = match ty.implements(quote!(Convert<i32>)) {
    Result::Ok(value) => value,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let boolean = match ty.implements(quote!(Convert<bool>)) {
    Result::Ok(value) => value,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let mut score: usize = 0;
  if marker {
    score += 1;
  }
  if !missing {
    score += 1;
  }
  if integer {
    score += 1;
  }
  if !boolean {
    score += 1;
  }
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(score))))
}

trait Marker {}
trait MissingTrait {}
trait Convert<T> {}

struct Flag {}

impl Marker for Flag {}
impl Convert<i32> for Flag {}

func main() -> i32 {
  implementation_score!(Flag) as i32
}
"#,
    );
    assert_eq!(runs("defs-implements", &source), 4);
}

#[test]
fn a_field_type_prints_its_declared_form() {
    let source = program(
        r#"
@macro_helper
func named_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let fields = match def.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  let field = match fields.at(0) {
    Option::Some(field) => field,
    Option::None => {
      return Result::Err(2);
    }
  };
  let ty = match field.type_of() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if ty.name().as_bytes().len() != 3 {
    return Result::Err(2);
  }
  Result::Ok(3)
}

@macro_helper
func generic_score_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  let fields = match def.fields() {
    Result::Ok(fields) => fields,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  let field = match fields.at(0) {
    Option::Some(field) => field,
    Option::None => {
      return Result::Err(2);
    }
  };
  let ty = match field.type_of() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return Result::Err(error.kind());
    }
  };
  if ty.name().as_bytes().len() != 1 {
    return Result::Err(2);
  }
  match ty.layout() {
    Option::Some(_) => {
      return Result::Err(2);
    }
    Option::None => {}
  }
  Result::Ok(2)
}

@supermacro
func named_score(input: Invocation) -> Outcome<Expr> {
  score_answer(named_score_of(input))
}

@supermacro
func generic_score(input: Invocation) -> Outcome<Expr> {
  score_answer(generic_score_of(input))
}

struct Named { count: i32 }
struct Holder<T> { value: T }

func main() -> i32 {
  let named = named_score!(Named) as i32;
  let generic = generic_score!(Holder<i32>) as i32;
  named * 10 + generic
}
"#,
    );
    assert_eq!(runs("defs-field-type", &source), 32);
}

#[test]
fn definition_metadata_reports_visibility_docs_attributes_and_span() {
    let source = program_with(
        r#"
@supermacro
func public_info(input: Invocation) -> Outcome<Expr> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(_) => {
      return failed("the definition did not resolve");
    }
  };
  if def.visibility().tag() != 2 {
    return failed("a public declaration did not report public");
  }
  if !def.has_docs() {
    return failed("a documented declaration reported no docs");
  }
  if def.docs().as_bytes().len() == 0 {
    return failed("a documented declaration reported empty docs");
  }
  if def.attribute_count() != 1 {
    return failed("the deprecated declaration did not report one attribute");
  }
  let span = def.span();
  if span_end(span) <= span_start(span) {
    return failed("the declaration span is empty");
  }
  let name_span = def.name_span();
  if span_start(name_span) < span_start(span) {
    return failed("the name span starts before the declaration");
  }
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(1))))
}

@supermacro
func private_info(input: Invocation) -> Outcome<Expr> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(_) => {
      return failed("the definition did not resolve");
    }
  };
  if def.visibility().tag() != 0 {
    return failed("a private declaration did not report private");
  }
  if def.has_docs() {
    return failed("an undocumented declaration reported docs");
  }
  if def.docs().as_bytes().len() != 0 {
    return failed("an undocumented declaration reported text");
  }
  if def.attribute_count() != 0 {
    return failed("an attribute-free declaration reported an attribute");
  }
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(0))))
}

/// A documented public declaration.
@deprecated(since: "0.1.0", note: "use Newer")
public struct Documented {
  value: i32,
}

struct Hidden {
  value: i32,
}

func main() -> i32 {
  public_info!(Documented) as i32 + private_info!(Hidden) as i32
}
"#,
        "use std::supermacro::raw::span_end;\nuse std::supermacro::raw::span_start;",
    );
    assert_eq!(runs("defs-metadata", &source), 1);
}

#[test]
fn fields_of_an_enum_is_an_error_value() {
    let source = program(
        r#"
@macro_helper
func enum_fields_kind_of(input: Invocation) -> Result<usize, usize> {
  let def = match def_of_invocation(input) {
    Result::Ok(def) => def,
    Result::Err(kind) => {
      return Result::Err(kind);
    }
  };
  match def.fields() {
    Result::Ok(_) => Result::Err(2),
    Result::Err(error) => Result::Ok(error.kind()),
  }
}

@supermacro
func fields_error(input: Invocation) -> Outcome<Expr> {
  score_answer(enum_fields_kind_of(input))
}

enum Empty {}

func main() -> i32 {
  fields_error!(Empty) as i32
}
"#,
    );
    assert_eq!(runs("defs-enum-fields", &source), 6);
}

#[test]
fn a_qualified_trait_path_is_an_unsupported_question() {
    let source = program(
        r#"
@supermacro
func path_error(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  match ty.implements(quote!(core::marker::Copy)) {
    Result::Ok(_) => failed("a qualified trait path was answered"),
    Result::Err(error) => ok(Expansion::of(TokenStream::from_handle(
      token_quote_usize(error.kind()),
    ))),
  }
}

struct Flag {}

func main() -> i32 {
  path_error!(Flag) as i32
}
"#,
    );
    assert_eq!(runs("defs-qualified-trait", &source), 6);
}

#[test]
fn impls_are_listed_in_declaration_order() {
    let source = program_with(
        r#"
@supermacro
func impls_score(_input: Invocation) -> Outcome<Expr> {
  let mark = match impls_of(quote!(Mark)) {
    Result::Ok(list) => list,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  if mark.len() != 2 {
    return failed("expected two implementations");
  }
  let mut index: usize = 0;
  while index < mark.len() {
    let implementation = match mark.at(index) {
      Option::Some(def) => def,
      Option::None => {
        return failed("a listed implementation is missing");
      }
    };
    if implementation.kind().tag() != 6 {
      return failed("the list does not hold implementation blocks");
    }
    index += 1;
  }
  let absent = match impls_of(quote!(Absent)) {
    Result::Ok(list) => list,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  if absent.len() != 0 {
    return failed("an unimplemented trait listed an implementation");
  }
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(mark.len() * 10),
  )))
}

trait Mark {}
trait Absent {}

struct First {}
struct Second {}

impl Mark for First {}
impl Mark for Second {}

func main() -> i32 {
  impls_score!() as i32
}
"#,
        "use std::supermacro::impls_of;",
    );
    assert_eq!(runs("defs-impls-order", &source), 20);
}

#[test]
fn impls_of_answers_the_refusal_kinds() {
    let source = program_with(
        r#"
@supermacro
func impls_refusals(_input: Invocation) -> Outcome<Expr> {
  let concrete = match impls_of(quote!(Flag)) {
    Result::Ok(_) => {
      return failed("a struct was answered as a trait");
    }
    Result::Err(error) => error.kind(),
  };
  let absent = match impls_of(quote!(MissingTrait)) {
    Result::Ok(_) => {
      return failed("an absent trait was answered");
    }
    Result::Err(error) => error.kind(),
  };
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(concrete * 10 + absent),
  )))
}

struct Flag {}

func main() -> i32 {
  impls_refusals!() as i32
}
"#,
        "use std::supermacro::impls_of;",
    );
    assert_eq!(runs("defs-impls-refusals", &source), 82);
}

#[test]
fn impls_of_a_qualified_path_is_unsupported() {
    let source = program_with(
        r#"
@supermacro
func impls_qualified(_input: Invocation) -> Outcome<Expr> {
  match impls_of(quote!(core::marker::Copy)) {
    Result::Ok(_) => failed("a qualified trait path was answered"),
    Result::Err(error) => ok(Expansion::of(TokenStream::from_handle(
      token_quote_usize(error.kind()),
    ))),
  }
}

func main() -> i32 {
  impls_qualified!() as i32
}
"#,
        "use std::supermacro::impls_of;",
    );
    assert_eq!(runs("defs-impls-qualified", &source), 6);
}

#[test]
fn kind_tags_round_trip() {
    let source = program_with(
        r#"
@supermacro
func kind_roundtrip(_input: Invocation) -> Outcome<Expr> {
  let mut index: usize = 1;
  let mut score: usize = 0;
  while index <= 14 {
    if DefKind::of(index).tag() != index {
      return failed("a kind tag did not round-trip");
    }
    score += index;
    index += 1;
  }
  if DefKind::of(15).tag() != 14 {
    return failed("an unknown tag was not `Other`");
  }
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(score))))
}

func main() -> i32 {
  kind_roundtrip!() as i32
}
"#,
        "use std::supermacro::DefKind;",
    );
    assert_eq!(runs("defs-kind-tags", &source), 105);
}

#[test]
fn implements_answers_the_refusal_kinds() {
    let source = program(
        r#"
@supermacro
func refusal_kinds(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let concrete = match ty.implements(quote!(Flag)) {
    Result::Ok(_) => {
      return failed("a struct was answered as a trait");
    }
    Result::Err(error) => error.kind(),
  };
  let absent = match ty.implements(quote!(Absent)) {
    Result::Ok(_) => {
      return failed("an absent trait was answered");
    }
    Result::Err(error) => error.kind(),
  };
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(concrete * 10 + absent),
  )))
}

struct Flag {}

func main() -> i32 {
  refusal_kinds!(Flag) as i32
}
"#,
    );
    assert_eq!(runs("defs-refusal-kinds", &source), 82);
}

#[test]
fn implements_reads_the_enclosing_items_bounds() {
    let source = program(
        r#"
@supermacro
func generic_marker(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  match ty.implements(quote!(Marker)) {
    Result::Ok(answer) => if answer {
      ok(Expansion::of(TokenStream::from_handle(token_quote_usize(42))))
    } else {
      failed("the generic bound was not visible")
    },
    Result::Err(error) => failed(error.message()),
  }
}

trait Marker {}
struct Flag {}
impl Marker for Flag {}

func bounded<T: Marker>(_value: T) -> i32 {
  generic_marker!(T) as i32
}

func main() -> i32 {
  bounded(Flag {})
}
"#,
    );
    assert_eq!(runs("defs-generic-bound", &source), 42);
}

#[test]
fn a_path_resolves_to_a_type_and_a_function() {
    let source = program(
        r#"
struct Pair { a: i32, b: i32 }
func answer() -> i32 { 7 }

@supermacro
func kind_of(input: Invocation) -> Outcome<Expr> {
  let def = match Def::resolve(input.tokens()) {
    Result::Ok(def) => def,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(def.kind().tag()),
  )))
}

func main() -> i32 {
  kind_of!(Pair) as i32 + kind_of!(answer) as i32
}
"#,
    );
    assert_eq!(runs("defs-resolve-path", &source), 5);
}

#[test]
fn a_missing_path_and_arguments_are_typed_refusals() {
    let source = program(
        r#"
struct Pair<T> { value: T }

@supermacro
func failure_kind(input: Invocation) -> Outcome<Expr> {
  match Def::resolve(input.tokens()) {
    Result::Ok(_) => failed("the path resolved"),
    Result::Err(error) => ok(Expansion::of(TokenStream::from_handle(
      token_quote_usize(error.kind()),
    ))),
  }
}

func main() -> i32 {
  failure_kind!(Missing) as i32 + failure_kind!(Pair<i32>) as i32
}
"#,
    );
    assert_eq!(runs("defs-resolve-refusals", &source), 8);
}

#[test]
fn a_declared_type_reports_its_layout() {
    let source = program(
        r#"
struct Pair { a: i32, b: i32 }
func answer() -> i32 { 7 }

@supermacro
func layout_of(input: Invocation) -> Outcome<Expr> {
  let def = match Def::resolve(input.tokens()) {
    Result::Ok(def) => def,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let ty = match def.declared_type() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let layout = match ty.layout() {
    Option::Some(layout) => layout,
    Option::None => {
      return failed("the declared type has no layout");
    }
  };
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(layout.size()),
  )))
}

func main() -> i32 {
  layout_of!(Pair) as i32 + layout_of!(answer) as i32
}
"#,
    );
    assert_eq!(runs("defs-declared-type", &source), 12);
}

#[test]
fn type_predicates_answer_copy_drop_and_sized() {
    let source = program(
        r#"
struct Tracked { value: i32 }

impl Drop for Tracked {
  func drop(self: *mut Tracked) {
    let _ = self;
  }
}

@supermacro
func facts(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let copy = match ty.is_copy() {
    Result::Ok(answer) => answer,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let drop = match ty.needs_drop() {
    Result::Ok(answer) => answer,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let sized = match ty.is_sized() {
    Result::Ok(answer) => answer,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let mut score: usize = 0;
  if copy {
    score = score + 2;
  }
  if drop {
    score = score + 2;
  }
  if sized {
    score = score + 1;
  }
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(score),
  )))
}

func main() -> i32 {
  facts!(i32) as i32 + facts!(Tracked) as i32 + facts!([i32]) as i32
}
"#,
    );
    assert_eq!(runs("defs-type-predicates", &source), 6);
}

#[test]
fn module_items_lists_the_invocations_module() {
    let source = program_with(
        r#"
struct Pair { a: i32, b: i32 }
func answer() -> i32 { 7 }

@supermacro
func count_module(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let items = match module_items(quote!()) {
    Result::Ok(items) => items,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let mut structs: usize = 0;
  let mut functions: usize = 0;
  let mut index: usize = 0;
  while index < items.len() {
    let def = match items.at(index) {
      Option::Some(def) => def,
      Option::None => {
        return failed("the item list changed while it was read");
      }
    };
    let kind = def.kind().tag();
    if kind == 1 {
      structs = structs + 1;
    } else if kind == 4 {
      functions = functions + 1;
    }
    index = index + 1;
  }
  let mut checks: usize = 0;
  if structs == 1 {
    checks = checks + 1;
  }
  if functions >= 2 {
    checks = checks + 1;
  }
  ok(Expansion::of(TokenStream::from_handle(
    token_quote_usize(checks * 21),
  )))
}

func main() -> i32 {
  count_module!() as i32
}
"#,
        "use std::supermacro::module_items;",
    );
    assert_eq!(runs("defs-module-items", &source), 42);
}

#[test]
fn a_body_query_sees_items_generated_by_the_item_fixed_point() {
    let source = program_with(
        r#"
@supermacro
func make(_input: Invocation) -> Outcome<Items> {
  ok(Expansion::of(quote! { struct Made { value: i32 } }))
}

make!();

@supermacro
func count(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let items = match module_items(quote!()) {
    Result::Ok(items) => items,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let mut structs: usize = 0;
  let mut index: usize = 0;
  while index < items.len() {
    let def = match items.at(index) {
      Option::Some(def) => def,
      Option::None => {
        return failed("the item list changed while it was read");
      }
    };
    if def.kind().tag() == 1 {
      structs = structs + 1;
    }
    index = index + 1;
  }
  if structs >= 1 {
    ok(Expansion::of(TokenStream::from_handle(token_quote_usize(42))))
  } else {
    failed("the generated struct is not in the item list")
  }
}

func main() -> i32 {
  count!() as i32
}
"#,
        "use std::supermacro::Items;\nuse std::supermacro::module_items;",
    );
    assert_eq!(runs("defs-module-items-generated", &source), 42);
}

#[test]
fn an_item_query_during_the_fixed_point_is_a_phase_error() {
    let source = program_with(
        r#"
@supermacro
func probe(input: Invocation) -> Outcome<Items> {
  let _ = input;
  match module_items(quote!()) {
    Result::Ok(_) => failed("the item list was answered while it was still expanding"),
    Result::Err(error) => if error.kind() == 5 {
      ok(Expansion::of(quote!()))
    } else {
      failed("the item query failed with the wrong kind")
    },
  }
}

probe!();

func main() -> i32 {
  42
}
"#,
        "use std::supermacro::Items;\nuse std::supermacro::module_items;",
    );
    assert_eq!(runs("defs-module-items-phase", &source), 42);
}

#[test]
fn a_literal_constant_value_is_readable() {
    let source = program(
        r#"
const ANSWER: i32 = 42;

@supermacro
func constant_score(input: Invocation) -> Outcome<Expr> {
  let def = match Def::resolve(input.tokens()) {
    Result::Ok(def) => def,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  let value = match def.const_value() {
    Result::Ok(value) => value,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  match value.as_int() {
    Option::Some(number) => if number == 42 {
      ok(Expansion::of(quote!(42)))
    } else {
      failed("the constant value is wrong")
    },
    Option::None => failed("the constant is not an integer"),
  }
}

func main() -> i32 {
  constant_score!(ANSWER)
}
"#,
    );
    assert_eq!(runs("defs-const-literal", &source), 42);
}

#[test]
fn a_computed_constant_is_evaluated() {
    let source = program(
        r#"
const COMPUTED: i32 = 40 + 2;

@supermacro
func computed_kind(input: Invocation) -> Outcome<Expr> {
  let def = match Def::resolve(input.tokens()) {
    Result::Ok(def) => def,
    Result::Err(error) => {
      return failed(error.message());
    }
  };
  match def.const_value() {
    Result::Ok(value) => match value.as_int() {
      Option::Some(number) => if number == 42 {
        ok(Expansion::of(quote!(42)))
      } else {
        failed("the computed constant value is wrong")
      },
      Option::None => failed("the computed constant is not an integer"),
    },
    Result::Err(error) => failed(error.message()),
  }
}

func main() -> i32 {
  computed_kind!(COMPUTED)
}
"#,
    );
    assert_eq!(runs("defs-const-computed", &source), 42);
}

#[test]
fn an_expression_type_is_a_phase_error() {
    let source = program_with(
        r#"
@supermacro
func expression_kind(input: Invocation) -> Outcome<Expr> {
  match type_of(input.tokens()) {
    Result::Ok(_) => failed("an expression type was answered before type checking"),
    Result::Err(error) => if error.kind() == 5 {
      ok(Expansion::of(quote!(5)))
    } else {
      failed("the expression query failed with the wrong kind")
    },
  }
}

func main() -> i32 {
  expression_kind!(1 + 2)
}
"#,
        "use std::supermacro::type_of;",
    );
    assert_eq!(runs("defs-expression-type-phase", &source), 5);
}
