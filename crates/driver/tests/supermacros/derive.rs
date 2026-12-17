//! Derive-form supermacros: group binding, input handles, append order, and
//! errors.
//!
//! Each case builds a real program with the shipped standard library and a
//! derive written in Seal. A case that produces a value runs the program and
//! pins its exit status; a refused case pins the diagnostic code and the words
//! that make it recognizable.

use std::process::{Command, Output};

use super::support::SourceFile;

/// The imports a derive case shares.
pub(super) const PRELUDE: &str = "\
use std::supermacro::DeriveInput;
use std::supermacro::Expansion;
use std::supermacro::ImplBuilder;
use std::supermacro::Items;
use std::supermacro::MemberRef;
use std::supermacro::Outcome;
use std::supermacro::StructBuilder;
use std::supermacro::failed;
use std::supermacro::items;
use std::supermacro::ok;
use std::supermacro::stream::TokenStream;
";

/// A derive named `mark_<name>` that adds `probe_<name>` to `ty`, returning
/// `value`.
fn probe(ty: &str, name: &str, value: i32) -> String {
    format!(
        r#"
@supermacro(form = derive, capabilities(emit))
func mark_{name}(input: DeriveInput) -> Outcome<Items> {{
  let _ = input;
  let builder = ImplBuilder::new(quote_text("{ty}"));
  let _ = builder.self_type(quote_text("{ty}"));
  let _ = builder.item(quote_text("func probe_{name}(self: *{ty}) -> i32 {{ {value} }}"));
  let decl = match builder.build() {{
    Result::Ok(decl) => decl,
    Result::Err(_) => {{
      return failed("the impl builder refused the output");
    }}
  }};
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}}
"#
    )
}

/// A derive that refuses unless `input.target()` has `fields` fields.
fn field_counter(fields: usize) -> String {
    format!(
        r#"
@supermacro(form = derive, capabilities(emit))
func count(input: DeriveInput) -> Outcome<Items> {{
  if input.target().fields().len() != {fields} {{
    return failed("the derive did not see every field");
  }}
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}}
"#
    )
}

/// A derive that refuses unless `input.target()` has `variants` variants.
fn variant_counter(variants: usize) -> String {
    format!(
        r#"
@supermacro(form = derive, capabilities(emit))
func count(input: DeriveInput) -> Outcome<Items> {{
  if input.target().variants().len() != {variants} {{
    return failed("the derive did not see every variant");
  }}
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}}
"#
    )
}

/// Composes a case from the shared imports, `definitions`, and `body`.
fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{definitions}{body}")
}

/// Builds `source` and returns the exit status of the program it produces.
pub(super) fn runs(name: &str, source: &str) -> i32 {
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

/// Type-checks `source` and requires a failure carrying `code` and `fragment`.
pub(super) fn rejects(name: &str, source: &str, code: &str, fragment: &str) -> Output {
    let file = SourceFile::new(name, source);
    let output = file.check();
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
    output
}

/// Returns the `expand.v1` document for `source`.
pub(super) fn expand_json(name: &str, source: &str) -> serde_json::Value {
    let file = SourceFile::new(name, source);
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(["expand", "--json"])
        .arg(file.path())
        .output()
        .expect("the compiler runs");
    assert!(
        output.status.success(),
        "{name}: expand failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("the output is one JSON document")
}

/// Returns the records of the supermacros the case wrote, in run order.
///
/// The standard library is compiled with every case and expands its own
/// declarative macros, so a document carries those records too. A case that
/// pins what its own macros did filters by kind; the library's declarative
/// records are the engine's business, tested by its own suites.
pub(super) fn host_records(document: &serde_json::Value) -> Vec<&serde_json::Value> {
    document["records"]
        .as_array()
        .expect("records is an array")
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .collect()
}

/// Returns the derive records in the document, in run order.
pub(super) fn derive_records(document: &serde_json::Value) -> Vec<&serde_json::Value> {
    host_records(document)
        .into_iter()
        .filter(|record| record["form"] == "derive")
        .collect()
}

/// The error the compiler wrote to stderr, when `source` does not build.
pub(super) fn refused(name: &str, source: &str) -> String {
    let file = SourceFile::new(name, source);
    let output = file.check();
    assert_eq!(
        output.status.code(),
        Some(1),
        "{name}: expected a failed build, got {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_body_that_builds_text_reports_and_emits_it() {
    // Building the output builds a `String`, which is a heap value: the run owns
    // it until its last statement, and the diagnostic it reports crosses the
    // boundary as text the body made rather than as a literal.
    let definitions = r#"
use std::string::String;
use std::supermacro::partial;
use std::supermacro::quote::quote_text;

@supermacro(form = derive, capabilities(emit))
func add_probe(input: DeriveInput) -> Outcome<Items> {
  let name = input.target().name().text();
  let mut body = String::new();
  body.push_str("impl Point { func probe_size(self: *Point) -> i32 { 7 } }");
  let mut note = String::new();
  note.push_str("derived for ");
  note.push_str(name);
  let expansion: Expansion<Items> = Expansion::of(quote_text(body.as_str()));
  partial(expansion, note.as_str())
}
"#;
    // The case writes its own imports: the shared prelude's builders would be
    // unused here, and an unused import is an error.
    let source = format!(
        "{definitions}{}",
        r#"
@derive(add_probe)
struct Point {
  x: i32,
}

func main() -> i32 {
  let point = Point { x: 1 };
  if point.probe_size() == 7 {
    return 0;
  }
  1
}
"#
    );
    let file = SourceFile::new("derive-text", &source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(
        build.status.success(),
        "the program did not build:\n{stderr}"
    );
    assert!(
        stderr.contains("derived for Point"),
        "the warning carries the text the body built: {stderr}"
    );
    let run = Command::new(&binary).output().expect("the program runs");
    let _ = std::fs::remove_file(&binary);
    assert_eq!(run.status.code(), Some(0));
}

#[test]
fn derive_span_points_at_the_name_in_the_group() {
    let definitions = r#"
use std::supermacro::FuncBuilder;
use std::supermacro::Ident;

@supermacro(form = derive, capabilities(emit))
func span_probe(input: DeriveInput) -> Outcome<Items> {
  let start = span_start(input.derive_span());
  let builder = FuncBuilder::new(Ident::new("probe_span").to_token());
  let _ = builder.return_type(quote_text("usize"));
  let _ = builder.body(quote! { { #start } });
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return failed(error.rule());
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}
"#;
    let body = r#"
@derive(span_probe)
struct User {
  value: u64,
}

func main() -> i32 {
  if probe_span() == OFFSET { 42 } else { 0 }
}
"#;
    let template = case(definitions, body);
    let offset = template
        .find("@derive(span_probe)")
        .expect("the derive group is in the source")
        + "@derive(".len();
    let source = template.replace("OFFSET", &offset.to_string());
    assert_eq!(runs("derive-span", &source), 42);
}

#[test]
fn the_typed_target_matches_the_node_target() {
    let definitions = r#"
use std::supermacro::decl_of;

@supermacro(form = derive, capabilities(emit))
func typed(input: DeriveInput) -> Outcome<Items> {
  let typed = input.decl();
  let plain = decl_of(input.target());
  if typed.kind() != plain.kind()
    || span_start(typed.node().span()) != span_start(plain.node().span())
    || span_end(typed.node().span()) != span_end(plain.node().span()) {
    return failed("decl() is not the derive target node");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let body = r#"
@derive(typed)
struct User {
  value: u64,
}

func main() -> i32 {
  0
}
"#;
    let source = case(definitions, body);
    assert_eq!(runs("derive-typed-target", &source), 0);
}

#[test]
fn the_existing_span_accessor_still_works() {
    let definitions = r#"
@supermacro(form = derive, capabilities(emit))
func span_alias(input: DeriveInput) -> Outcome<Items> {
  if input.span() != input.derive_span() {
    return failed("span() and derive_span() disagree");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let body = r#"
@derive(span_alias)
struct User {
  value: u64,
}

func main() -> i32 {
  0
}
"#;
    let source = case(definitions, body);
    assert_eq!(runs("derive-span-alias", &source), 0);
}

#[test]
fn a_derive_appends_after_the_target() {
    let source = case(
        &probe("User", "MARK", 7),
        r#"
@derive(mark_MARK)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe_MARK()
}
"#,
    );
    assert_eq!(runs("derive-appends", &source), 7);

    let document = expand_json("derive-appends", &source);
    let records = derive_records(&document);
    assert_eq!(records.len(), 1, "one derive ran: {document}");
    assert_eq!(records[0]["macro"], "mark_MARK", "{document}");
    assert!(
        records[0]["printed"]
            .as_str()
            .is_some_and(|printed| printed.contains("impl User")),
        "the derive emitted the impl: {document}"
    );
}

#[test]
fn two_derives_keep_written_order() {
    let definitions = format!(
        "{}{}",
        probe("User", "FIRST", 1),
        probe("User", "SECOND", 2)
    );
    let body = r#"
@derive(mark_FIRST, mark_SECOND)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe_SECOND() * 10 + user.probe_FIRST()
}
"#;
    let source = case(&definitions, body);
    assert_eq!(runs("derive-order", &source), 21);

    let document = expand_json("derive-order", &source);
    let records = derive_records(&document);
    assert_eq!(records.len(), 2, "both derives ran: {document}");
    assert_eq!(records[0]["macro"], "mark_FIRST", "{document}");
    assert_eq!(records[1]["macro"], "mark_SECOND", "{document}");
}

#[test]
fn a_derive_output_follows_the_previous_one() {
    // Both derives in the group read the same declaration: chaining the target
    // through the previous output would hand the second derive an impl.
    let definitions = format!(
        "{}{}",
        probe("User", "FIRST", 1),
        probe("User", "SECOND", 2)
    );
    let body = r#"
@derive(mark_FIRST, mark_SECOND)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe_SECOND() - user.probe_FIRST()
}
"#;
    let source = case(&definitions, body);
    assert_eq!(runs("derive-target", &source), 1);

    let document = expand_json("derive-target", &source);
    let records = derive_records(&document);
    assert_eq!(records.len(), 2, "{document}");
    assert_eq!(
        records[0]["target"], records[1]["target"],
        "both derives bind to the same declaration: {document}"
    );
}

#[test]
fn a_derive_sees_the_attribute_output() {
    // The attribute re-emits the declaration unchanged, so the group still has
    // its target. The derive then reads the item the attribute left behind.
    let definitions = format!(
        r#"
@supermacro(form = attribute, capabilities(emit))
func identity(input: AttributeInput) -> Outcome<Items> {{
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}}
{}"#,
        probe("User", "SEEN", 3)
    );
    let body = r#"
@identity
@derive(mark_SEEN)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe_SEEN()
}
"#;
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(&definitions, body)
    );
    assert_eq!(runs("derive-attribute", &source), 3);

    let document = expand_json("derive-attribute", &source);
    let records = derive_records(&document);
    assert_eq!(
        records.len(),
        1,
        "the derive ran after the attribute: {document}"
    );
}

#[test]
fn the_derive_name_is_available() {
    let definitions = r#"
@supermacro(form = derive, capabilities(emit))
func probe(input: DeriveInput) -> Outcome<Items> {
  if input.name().name() != "probe" {
    return failed("the derive name is not the name it was registered under");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(probe)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("derive-name", &source), 0);
}

#[test]
fn the_group_is_removed_from_the_target_view() {
    // The target still carries its inert attributes, but the group is gone.
    let definitions = r#"
@supermacro(form = derive, capabilities(emit))
func bare(input: DeriveInput) -> Outcome<Items> {
  if input.target().attributes().len() != 0 {
    return failed("the target still carries the derive group");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(bare)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("derive-view", &source), 0);
}

#[test]
fn a_removed_target_is_e2334() {
    let definitions = format!(
        r#"
@supermacro(form = attribute, capabilities(emit))
func erase(input: AttributeInput) -> Outcome<Items> {{
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}}
{}"#,
        probe("User", "GONE", 1)
    );
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(
            &definitions,
            r#"
@erase
@derive(mark_GONE)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#
        )
    );
    rejects(
        "derive-removed",
        &source,
        "E2334",
        "the derive group has no target",
    );
}

#[test]
fn a_rebuilt_target_is_e2334() {
    let definitions = format!(
        r#"
@supermacro(form = attribute, capabilities(emit))
func rebuild(input: AttributeInput) -> Outcome<Items> {{
  let target = decl_of(input.target());
  let builder = StructBuilder::new(target.node().name());
  let _ = builder.field(quote_text("id: u64"));
  let decl = match builder.build() {{
    Result::Ok(decl) => decl,
    Result::Err(_) => {{
      return failed("the struct builder refused the output");
    }}
  }};
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}}
{}"#,
        probe("User", "REBUILT", 1)
    );
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(
            &definitions,
            r#"
@rebuild
@derive(mark_REBUILT)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#
        )
    );
    rejects(
        "derive-rebuilt",
        &source,
        "E2334",
        "the derive group has no target",
    );
}

#[test]
fn a_target_emitted_twice_is_refused() {
    // Emitting the same declaration twice is a duplicate name, and the name
    // collision is reported before the derive group runs. The group's
    // "no single target" check stays as a defensive path for a target that
    // reaches the pass twice under different names.
    let definitions = format!(
        r#"
@supermacro(form = attribute, capabilities(emit))
func twice(input: AttributeInput) -> Outcome<Items> {{
  let list = items();
  let _ = list.push(decl_of(input.target()));
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}}
{}"#,
        probe("User", "TWICE", 1)
    );
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(
            &definitions,
            r#"
@twice
@derive(mark_TWICE)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#
        )
    );
    let stderr = refused("derive-twice", &source);
    assert!(
        stderr.contains("error[E2332]") && stderr.contains("defined twice"),
        "the duplicate is refused: {stderr}"
    );
}

#[test]
fn a_duplicate_derive_name_is_refused() {
    // A second definition with the same spelling is the duplicate-definition
    // error, not a silent choice between the two.
    let definitions = format!(
        r#"
macro mark_SHARED -> item {{
  () => {{
    const MARK: i32 = 1;
  }}
}}
{}"#,
        probe("User", "SHARED", 2)
    );
    let source = case(
        &definitions,
        r#"
@derive(mark_SHARED)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let stderr = refused("derive-duplicate", &source);
    assert!(
        stderr.contains("error[E2001]") && stderr.contains("defined twice"),
        "the duplicate is refused: {stderr}"
    );
}

#[test]
fn a_derive_on_a_function_is_e2317() {
    let source = case(
        &probe("User", "FUNC", 1),
        r#"
@derive(mark_FUNC)
func answer() -> i32 {
  0
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "derive-on-function",
        &source,
        "E2317",
        "not to a free function",
    );
}

#[test]
fn a_derive_on_an_impl_is_e2317() {
    let source = case(
        &probe("User", "IMPL", 1),
        r#"
struct User {
  id: u64,
}

@derive(mark_IMPL)
impl User {
  func answer() -> i32 {
    0
  }
}

func main() -> i32 {
  0
}
"#,
    );
    rejects("derive-on-impl", &source, "E2317", "not to an impl block");
}

#[test]
fn a_derive_over_generics() {
    let source = case(
        &field_counter(2),
        r#"
@derive(count)
struct Pair<T> {
  left: T,
  right: T,
}

func main() -> i32 {
  let pair = Pair { left: 1, right: 2 };
  pair.left + pair.right
}
"#,
    );
    assert_eq!(runs("derive-generic", &source), 3);
}

#[test]
fn a_derive_over_an_enum_with_payloads() {
    let source = case(
        &probe("Shape", "ENUM", 4),
        r#"
@derive(mark_ENUM)
enum Shape {
  Dot,
  Circle(u64),
}

func main() -> i32 {
  let shape = Shape::Circle(3);
  let probe = shape.probe_ENUM();
  let value = match shape {
    Shape::Dot => 0,
    Shape::Circle(radius) => radius as i32,
  };
  value + probe
}
"#,
    );
    assert_eq!(runs("derive-enum", &source), 7);
}

#[test]
fn a_derive_over_a_union() {
    let source = case(
        &probe("Bits", "UNION", 6),
        r#"
@derive(mark_UNION)
union Bits {
  integer: u64,
  float: f64,
}

func main() -> i32 {
  let bits = Bits { integer: 1 };
  bits.probe_UNION()
}
"#,
    );
    assert_eq!(runs("derive-union", &source), 6);
}

#[test]
fn a_derive_emits_an_impl_that_runs() {
    let source = case(
        &probe("User", "PROBE", 9),
        r#"
@derive(mark_PROBE)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe_PROBE()
}
"#,
    );
    assert_eq!(runs("derive-impl", &source), 9);
}

#[test]
fn two_derives_compose_on_a_generic_struct() {
    let definitions = r#"
@supermacro(form = derive, capabilities(emit))
func left(input: DeriveInput) -> Outcome<Items> {
  if input.name().name() != "left" {
    return failed("the first derive did not run");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro(form = derive, capabilities(emit))
func right(input: DeriveInput) -> Outcome<Items> {
  if input.name().name() != "right" {
    return failed("the second derive did not run");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(left, right)
struct Holder<T> {
  value: T,
}

func main() -> i32 {
  let holder = Holder { value: 1 };
  holder.value
}
"#,
    );
    assert_eq!(runs("derive-generic-pair", &source), 1);
}

#[test]
fn a_derive_over_an_enum_matches_every_variant() {
    let source = case(
        &variant_counter(3),
        r#"
@derive(count)
enum Shape {
  Dot,
  Circle(u64),
  Square { side: u64 },
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("derive-variants", &source), 0);
}

#[test]
fn a_derive_over_a_union_names_every_field() {
    let source = case(
        &field_counter(2),
        r#"
@derive(count)
union Bits {
  integer: u64,
  float: f64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("derive-union-fields", &source), 0);
}

#[test]
fn an_impl_derive_skips_a_member_helper() {
    // The helper is claimed before the impl builder runs, so the generated impl
    // still compiles and the program reaches it.
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func probe(input: DeriveInput) -> Outcome<Items> {
  let field = input.helpers(MemberRef::Field(0));
  if field.len() != 1 || field.at(0).path().tokens().at(0).text() != "skip" {
    return failed("the derive did not see the field helper");
  }
  let builder = ImplBuilder::new(quote_text("User"));
  let _ = builder.self_type(quote_text("User"));
  let _ = builder.item(quote_text("func probe(self: *User) -> i32 { 9 }"));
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
"#;
    let source = case(
        definitions,
        r#"
@derive(probe)
struct User {
  @skip
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe()
}
"#,
    );
    assert_eq!(runs("derive-impl-helper", &source), 9);
}

#[test]
fn a_body_that_calls_another_macro_keeps_its_own_tree() {
    // A definition is compiled on demand, in the middle of the body that needs
    // it. The pass must return to that body, or the statements after the call
    // are read from the definition's tree.
    let definitions = r#"
use std::supermacro::Expr;
use std::supermacro::Invocation;

@supermacro(form = bang, capabilities(emit))
func one(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  ok(Expansion::of(quote_text("1")))
}

@supermacro(form = derive, capabilities(emit))
func counted(input: DeriveInput) -> Outcome<Items> {
  let mut total = 0;
  total = total + 1;
  total = total + 1;
  total = total + 1;
  total = total + one!();
  total = total + 1;
  total = total + 1;
  if total != 6 {
    return failed("the body lost its own statements");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let body = r#"
@derive(counted)
struct User {
  value: u64,
}

func main() -> i32 {
  0
}
"#;
    assert_eq!(runs("derive-nested-call", &case(definitions, body)), 0);
}

#[test]
fn the_standard_library_derive_refuses_a_union() {
    let source = "\
use std::fmt::Developer;

@derive(Developer)
union Bits {
  whole: u32,
  half: u16,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-union", source);
    assert!(
        stderr.contains("a union writes its own Format<Developer>"),
        "the refusal names the reason: {stderr}"
    );
    assert!(
        stderr.contains("reading an inactive field is undefined"),
        "the refusal explains the undefined read: {stderr}"
    );
}

#[test]
fn the_standard_library_derive_leaves_a_manual_implementation_to_the_compiler() {
    let source = "\
use std::fmt::Developer;
use std::fmt::Error;
use std::fmt::Format;
use std::fmt::Formatter;
use std::result::Result;

@derive(Developer)
struct Point {
  x: i32,
}

impl Format<Developer> for Point {
  func fmt(self: *Point, f: *mut Formatter) -> Result<(), Error> {
    f.write_literal(\"x\")
  }
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-duplicate", source);
    assert!(
        stderr.contains("error[E2021]"),
        "the duplicate implementation is the report: {stderr}"
    );
    assert!(
        stderr.contains("is already implemented for `Point`"),
        "the diagnostic names the type: {stderr}"
    );
}

#[test]
fn an_unresolved_receiver_in_a_derive_body_is_a_name_error() {
    // The receiver of a method call that does not resolve is an error node, so
    // the call has no method to lower. The build reports the name and stops:
    // a body with an error is never run, and the diagnostic is the report.
    let source = format!(
        "{PRELUDE}\n\
         @supermacro(form = derive, capabilities(emit))\n\
         func mark_broken(input: DeriveInput) -> Outcome<Items> {{\n\
           let _ = input;\n\
           let _ = absent().total();\n\
           ok(Expansion::of(items().to_tokens()))\n\
         }}\n\n\
         @derive(mark_broken)\n\
         struct Point {{ x: i32 }}\n\n\
         func main() -> i32 {{ 0 }}\n"
    );
    let output = rejects(
        "derive-absent-receiver",
        &source,
        "E2002",
        "cannot find `absent`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn the_standard_library_derives_build_and_run_every_trait() {
    let source = "\
@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Point {
  x: i32,
  y: i32,
}

@derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)
enum Choice {
  None,
  One(i32),
}

func main() -> i32 {
  let point = Point::default();
  let copy = point;
  if !point.eq(&copy) {
    return 1;
  }
  let none = Choice::None;
  let one = Choice::One(1);
  if none.eq(&one) {
    return 2;
  }
  if !none.lt(&one) {
    return 3;
  }
  0
}
";
    assert_eq!(runs("derive-stdlib-all", source), 0);
    let file = SourceFile::new("derive-stdlib-no-warning", source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the program checks: {stderr}");
    assert!(
        !stderr.contains("warning[unused_helper]"),
        "the public Default helper declares no warning: {stderr}"
    );
}

#[test]
fn the_standard_library_trait_derives_refuse_a_union() {
    let cases = [
        (
            "Clone",
            "a union writes its own Clone: reading an inactive field is undefined",
        ),
        (
            "PartialEq",
            "a union writes its own PartialEq: reading an inactive field is undefined",
        ),
        (
            "PartialOrd",
            "a union writes its own PartialOrd: reading an inactive field is undefined",
        ),
        (
            "Ord",
            "a union writes its own Ord: reading an inactive field is undefined",
        ),
        (
            "Hash",
            "a union writes its own Hash: reading an inactive field is undefined",
        ),
        (
            "Default",
            "a union writes its own Default: a default value cannot choose an active field",
        ),
    ];
    for (derive, message) in cases {
        let source = format!(
            "@derive({derive})\nunion Bits {{\n  whole: u32,\n  half: u16,\n}}\n\nfunc main() -> i32 {{\n  0\n}}\n"
        );
        let stderr = refused(&format!("derive-stdlib-union-{derive}"), &source);
        assert!(
            stderr.contains(message),
            "{derive}: expected {message:?} in: {stderr}"
        );
    }
}

#[test]
fn a_union_derives_copy_and_reuses_the_value() {
    let source = "\
@derive(Copy)
union Bits {
  whole: u32,
  half: u16,
}

func main() -> i32 {
  let bits = Bits { whole: 1u32 };
  let first = bits;
  let second = bits;
  let _ = first;
  let _ = second;
  0
}
";
    assert_eq!(runs("derive-stdlib-union-copy", source), 0);
}

#[test]
fn a_derived_default_requires_one_marked_unit_variant() {
    let missing = "\
@derive(Default)
enum Mode {
  Auto,
  Manual,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-default-missing", missing);
    assert!(
        stderr.contains("a derived Default needs one unit variant marked `@default`"),
        "{stderr}"
    );

    let duplicate = "\
@derive(Default)
enum Mode {
  @default
  Auto,
  @default
  Manual,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-default-duplicate", duplicate);
    assert!(
        stderr.contains("a derived Default selects one variant; remove the extra `@default`"),
        "{stderr}"
    );

    let payload = "\
@derive(Default)
enum Mode {
  @default
  Auto(i32),
  Manual,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-default-payload", payload);
    assert!(
        stderr.contains("the variant a derived Default selects must be a unit variant"),
        "{stderr}"
    );
}

#[test]
fn a_derived_default_refuses_a_field_helper() {
    let source = "\
@derive(Default)
struct Mode {
  @default
  value: i32,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-default-field", source);
    assert!(
        stderr.contains("the `default` helper applies to an enum variant, not to a field"),
        "{stderr}"
    );
}

#[test]
fn a_derived_trait_reports_a_field_without_the_trait() {
    let source = "\
struct NoClone {
  value: i32,
}

@derive(Clone)
struct Wrapper {
  inner: NoClone,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-missing-field-trait", source);
    assert!(
        stderr.contains("no method named `clone` is available for `NoClone`"),
        "{stderr}"
    );
}

#[test]
fn a_derived_copy_validates_every_field() {
    let source = "\
use std::string::String;

@derive(Copy)
struct Label {
  text: String,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-copy-field", source);
    assert!(
        stderr.contains("error[E3077]") && stderr.contains("which is not `Copy`"),
        "{stderr}"
    );
}

#[test]
fn a_derived_eq_requires_a_partial_eq_implementation() {
    let source = "\
@derive(Eq)
struct Point {
  x: i32,
}

func main() -> i32 {
  0
}
";
    let stderr = refused("derive-eq-without-partial", source);
    assert!(
        stderr.contains("error[E3153]")
            && stderr.contains("the implementation of `Eq` for `Point` requires `PartialEq`"),
        "{stderr}"
    );
}

#[test]
fn a_derived_copy_reuses_generic_and_lifetime_values() {
    let source = "\
static GLOBAL: i32 = 5;

@derive(Copy)
struct Held<'a, T> {
  value: T,
  view: *'a i32,
}

func main() -> i32 {
  let held = Held { value: 2, view: &GLOBAL };
  let first = held;
  let second = held;
  if *first.view == 5 && *second.view == 5 && first.value == 2 && second.value == 2 {
    0
  } else {
    1
  }
}
";
    assert_eq!(runs("derive-copy-generic", source), 0);
}

#[test]
fn a_derived_developer_formats_region_and_const_parameters() {
    let source = r#"
use std::fmt::Developer;

static GLOBAL: i32 = 7;

trait Marker {}

impl Marker for i32 {}

@derive(Developer)
struct View<'a> {
  value: *'a i32,
}

@derive(Developer)
struct Bounded<T: Marker> {
  value: T,
}

@derive(Developer)
struct Fixed<const N: usize, T>
where
  T: Marker,
{
  value: T,
}

@derive(Developer)
enum Rendered<'a, const N: usize, T>
where
  T: Marker,
{
  Empty,
  Value { view: *'a i32, value: T },
  Tuple(*'a i32),
}

func make_rendered<'a, const N: usize, T>(view: *'a i32, value: T) -> Rendered<'a, N, T>
where
  T: Marker,
{
  Rendered::Value { view: view, value: value }
}

func main() -> i32 {
  let view = View { value: &GLOBAL };
  let bounded = Bounded { value: 3 };
  let fixed: Fixed<4, i32> = Fixed { value: 4 };
  let rendered = make_rendered::<4, i32>(&GLOBAL, 5);
  let empty: Rendered<4, i32> = Rendered::Empty;
  let expected = "View { value: 7 }|Bounded { value: 3 }|Fixed { value: 4 }|Value { view: 7, value: 5 }|Empty";
  if format!("{:?}|{:?}|{:?}|{:?}|{:?}", view, bounded, fixed, rendered, empty).as_str()
    == expected
  {
    0
  } else {
    1
  }
}
"#;
    assert_eq!(runs("derive-developer-generic", source), 0);
}

#[test]
fn the_standard_library_derives_accept_const_generic_parameters() {
    let source = r#"
use std::hash::DefaultHasher;
use std::hash::Hash;

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Buffer<const N: usize> {
  value: i32,
}

func digest<T: Hash>(value: *T) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}

func main() -> i32 {
  let zero: Buffer<4> = Buffer::default();
  let origin: Buffer<4> = Buffer { value: 0 };
  let first: Buffer<4> = Buffer { value: 3 };
  let copy = first;
  let clone = first.clone();
  if !zero.eq(&origin) {
    return 1;
  }
  if !first.eq(&copy) {
    return 2;
  }
  if !first.eq(&clone) {
    return 3;
  }
  if !first.cmp(&clone).is_eq() {
    return 4;
  }
  if digest(&first) != digest(&clone) {
    return 5;
  }
  0
}
"#;
    assert_eq!(runs("derive-const-generic", source), 0);
}

#[test]
fn the_prelude_names_the_derive_and_its_trait() {
    let source = "\
@derive(Developer)
struct Point {
  x: i32,
  y: i32,
}

func main() -> i32 {
  let point = Point { x: 1, y: 2 };
  if format!(\"{:?}\", point).as_str() == \"Point { x: 1, y: 2 }\" {
    return 0;
  }
  1
}
";
    assert_eq!(runs("derive-prelude", source), 0);
}

#[test]
fn a_data_macro_generates_a_struct_with_every_standard_derive() {
    let source = r#"
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::supermacro::Expansion;
use std::supermacro::Ident;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::ok;
use std::supermacro::quote::quote_join;
use std::supermacro::quote::quote_text;

@supermacro(capabilities(emit))
func data(input: Ident) -> Outcome<Items> {
  let head = quote_text(
    "@derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash) public struct ",
  );
  let body = quote_text(" { value: i32, count: i32 }");
  let mut stream = quote_join(head, input.to_stream());
  stream = quote_join(stream, body);
  ok(Expansion::of(stream))
}

data!(Pair);

func digest<T: Hash>(value: *T) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}

func main() -> i32 {
  let first = Pair { value: 1, count: 2 };
  let copied = first;
  let cloned = first.clone();
  let different = Pair { value: 2, count: 1 };
  let smaller = Pair { value: 1, count: 1 };
  let larger = Pair { value: 1, count: 3 };
  if !first.eq(&copied) || !first.eq(&cloned) || !first.ne(&different) {
    return 1;
  }
  if !first.cmp(&copied).is_eq() || !smaller.cmp(&first).is_lt() {
    return 2;
  }
  if !first.lt(&larger) || !first.partial_cmp(&copied).unwrap().is_eq() {
    return 3;
  }
  if digest(&first) != digest(&copied) || digest(&smaller) == digest(&larger) {
    return 4;
  }
  0
}
"#;
    assert_eq!(runs("supermacro-data-derive", source), 0);
}
