//! Attribute-form supermacros: replacement, target reconstruction, and errors.
//!
//! Each case builds a real program with the shipped standard library. A case
//! that produces a value runs the program and pins its exit status; a case that
//! must be refused pins the diagnostic code and the words that make it
//! recognizable.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use super::support::SourceFile;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// The imports an attribute case shares.
const PRELUDE: &str = "\
use std::supermacro::AttributeInput;
use std::supermacro::Expansion;
use std::supermacro::Items;
use std::supermacro::MemberRef;
use std::supermacro::Outcome;
use std::supermacro::failed;
use std::supermacro::decl_of;
use std::supermacro::items;
use std::supermacro::ok;
use std::supermacro::stream::TokenStream;
";

/// The definition that re-emits the annotated declaration unchanged.
const IDENTITY: &str = r#"
@supermacro(form = attribute, capabilities(emit))
func identity(input: AttributeInput) -> Outcome<Items> {
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}
"#;

/// A definition that removes the declaration it annotates.
const ERASE: &str = r#"
@supermacro(form = attribute, capabilities(emit))
func erase(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;

/// Composes a case from the shared imports, the identity definition, and `body`.
fn identity_case(body: &str) -> String {
    format!("{PRELUDE}{IDENTITY}{body}")
}

/// The import a case whose replacement builds a function needs.
const FUNC_BUILDER: &str = "use std::supermacro::FuncBuilder;\n";

/// The imports a case whose replacement builds a struct needs.
const STRUCT_BUILDER: &str =
    "use std::supermacro::StructBuilder;\nuse std::supermacro::Visibility;\n";

/// Composes a case that imports `imports` before the identity definition.
fn builder_case(imports: &str, body: &str) -> String {
    format!("{PRELUDE}{imports}{IDENTITY}{body}")
}

/// Composes a case from the shared imports, the erasing definition, and `body`.
fn erase_case(body: &str) -> String {
    format!("{PRELUDE}{ERASE}{body}")
}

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

/// Type-checks `source` and requires a failure carrying `code` and `fragment`.
fn rejects(name: &str, source: &str, code: &str, fragment: &str) -> Output {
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
fn expand_json(name: &str, source: &str) -> serde_json::Value {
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

/// Returns the `printed` field of the supermacro record that ran `macro_name`.
fn supermacro_printed(document: &serde_json::Value, macro_name: &str) -> String {
    document["records"]
        .as_array()
        .expect("records is an array")
        .iter()
        .find(|record| {
            record["kind"] == "supermacro" && record["macro"].as_str() == Some(macro_name)
        })
        .and_then(|record| record["printed"].as_str())
        .unwrap_or_else(|| panic!("no supermacro record for {macro_name}: {document}"))
        .to_owned()
}

/// Returns the `printed` field of the declarative record that ran `macro_name`.
fn declarative_printed(document: &serde_json::Value, macro_name: &str) -> String {
    document["records"]
        .as_array()
        .expect("records is an array")
        .iter()
        .find(|record| {
            record["kind"] == "declarative" && record["macro"].as_str() == Some(macro_name)
        })
        .and_then(|record| record["printed"].as_str())
        .unwrap_or_else(|| panic!("no declarative record for {macro_name}: {document}"))
        .to_owned()
}

/// A source file, a manifest, and a build directory, removed on drop.
struct Package {
    root: PathBuf,
}

impl Package {
    fn new(name: &str, manifest: &str, source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-driver-attribute-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the package directory is created");
        std::fs::write(root.join("seal.toml"), manifest).expect("the manifest is writable");
        std::fs::write(root.join("main.sl"), source).expect("the source is writable");
        Self { root }
    }

    fn build(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(self.root.join("main.sl"))
            .arg("-o")
            .arg(self.root.join("main.bin"))
            .output()
            .expect("the compiler runs")
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_typed_target_is_the_same_declaration_as_the_node() {
    let body = r#"
@supermacro(form = attribute, capabilities(emit))
func typed(input: AttributeInput) -> Outcome<Items> {
  let typed = input.decl();
  let plain = decl_of(input.target());
  if typed.kind() != plain.kind()
    || span_start(typed.node().span()) != span_start(plain.node().span())
    || span_end(typed.node().span()) != span_end(plain.node().span()) {
    return failed("decl() is not the target node");
  }
  let list = items();
  let _ = list.push(typed);
  ok(Expansion::of(list.to_tokens()))
}

@typed
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 7 };
  user.id as i32
}
"#;
    let source = format!("{PRELUDE}{body}");
    assert_eq!(runs("attribute-typed-target", &source), 7);
}

#[test]
fn attribute_span_points_at_the_invoking_attribute() {
    let body = r#"
use std::supermacro::FuncBuilder;
use std::supermacro::Ident;

@supermacro(form = attribute, capabilities(emit))
func span_attribute(input: AttributeInput) -> Outcome<Items> {
  let start = span_start(input.attribute_span());
  let builder = FuncBuilder::new(Ident::new("probe").to_token());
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

@span_attribute
struct Dummy {}

func main() -> i32 {
  if probe() == OFFSET { 42 } else { 0 }
}
"#;
    let template = format!("{PRELUDE}{body}");
    let offset = template
        .find("@span_attribute")
        .expect("the attribute is in the source");
    let source = template.replace("OFFSET", &offset.to_string());
    assert_eq!(runs("attribute-span", &source), 42);
}

#[test]
fn a_claimed_member_helper_is_read_and_removed() {
    let body = r#"
@supermacro(form = attribute, helper(skip), capabilities(emit))
func member_helper(input: AttributeInput) -> Outcome<Items> {
  let helper = input.helpers(MemberRef::Field(0));
  if helper.len() != 1 {
    return failed("the member helper is missing");
  }
  if helper.at(0).path().tokens().at(0).text() != "skip" {
    return failed("the member helper has the wrong path");
  }
  let target = input.decl();
  let fields = target.node().fields();
  if fields.len() != 1 || fields.at(0).attributes().len() != 0 {
    return failed("the helper is still on the target");
  }
  let list = items();
  let _ = list.push(target);
  ok(Expansion::of(list.to_tokens()))
}

@member_helper
struct User {
  @skip
  id: u64,
}

func main() -> i32 {
  let user = User { id: 7 };
  user.id as i32
}
"#;
    let source = format!("{PRELUDE}{body}");
    assert_eq!(runs("attribute-member-helper", &source), 7);
}

#[test]
fn a_claimed_item_helper_is_read_and_removed() {
    let body = r#"
@supermacro(form = attribute, helper(@tag), capabilities(emit))
func item_helper(input: AttributeInput) -> Outcome<Items> {
  let helper = input.helpers(MemberRef::Target());
  if helper.len() != 1 {
    return failed("the item helper is missing");
  }
  if helper.at(0).path().tokens().at(0).text() != "tag" {
    return failed("the item helper has the wrong path");
  }
  let target = input.decl();
  if target.node().attributes().len() != 0 {
    return failed("the helper is still on the target");
  }
  let list = items();
  let _ = list.push(target);
  ok(Expansion::of(list.to_tokens()))
}

@tag
@item_helper
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 7 };
  user.id as i32
}
"#;
    let source = format!("{PRELUDE}{body}");
    assert_eq!(runs("attribute-item-helper", &source), 7);
}

#[test]
fn an_undeclared_helper_is_still_e2119() {
    let body = r#"
@supermacro(form = attribute, helper(skip), capabilities(emit))
func check(input: AttributeInput) -> Outcome<Items> {
  let target = input.decl();
  let list = items();
  let _ = list.push(target);
  ok(Expansion::of(list.to_tokens()))
}

@check
struct User {
  @tag
  id: u64,
}

func main() -> i32 {
  0
}
"#;
    let source = format!("{PRELUDE}{body}");
    rejects(
        "attribute-undeclared-helper",
        &source,
        "E2119",
        "unknown attribute `@tag`",
    );
}

#[test]
fn a_helper_on_a_wrong_position_is_still_e2319() {
    let body = r#"
@supermacro(form = attribute, helper(@tag), capabilities(emit))
func check(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@check
struct User {
  @tag
  id: u64,
}

func main() -> i32 {
  0
}
"#;
    let source = format!("{PRELUDE}{body}");
    rejects(
        "attribute-helper-wrong-position",
        &source,
        "E2319",
        "decorates the annotated type, not a member",
    );
}

#[test]
fn an_attribute_replaces_its_target() {
    let source = identity_case(
        r#"
@identity
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 7 };
  user.id as i32
}
"#,
    );
    assert_eq!(runs("attribute-replaces", &source), 7);
}

#[test]
fn the_output_keeps_source_order() {
    // Each attribute owns its own invocation: the first record names the first
    // item, the second the second, and neither reuses the other's target.
    let source = identity_case(
        r#"
@identity
struct First {
  value: u64,
}

@identity
struct Second {
  value: u64,
}

func main() -> i32 {
  let first = First { value: 1 };
  let second = Second { value: 2 };
  (first.value + second.value) as i32
}
"#,
    );
    let document = expand_json("attribute-order", &source);
    let records: Vec<&serde_json::Value> = document["records"]
        .as_array()
        .expect("records")
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .collect();
    assert_eq!(records.len(), 2, "one record per attribute: {document}");
    assert!(
        records[0]["call"]["start"]["offset"].as_u64()
            < records[1]["call"]["start"]["offset"].as_u64(),
        "records follow source order: {document}"
    );
    assert!(
        supermacro_printed(&document, "identity").contains("struct First"),
        "the first record owns the first target: {document}"
    );
}

#[test]
fn an_attribute_can_add_a_field() {
    // The replacement keeps the name the caller wrote, so `main` can still reach
    // it: a name introduced by `token_lex` is hygienic and would be invisible.
    let source = builder_case(
        STRUCT_BUILDER,
        r#"
@supermacro(form = attribute, capabilities(emit))
func add_field(input: AttributeInput) -> Outcome<Items> {
  let target = decl_of(input.target());
  let node = target.node();
  let fields = node.fields();
  let builder = StructBuilder::new(node.name());
  let _ = builder.visibility(Visibility::Public);
  let mut index: usize = 0;
  while index < fields.len() {
    let _ = builder.field(fields.at(index).tokens());
    index = index + 1;
  }
  let _ = builder.field(quote_text("name: u64"));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return Outcome::Failed(Diagnostic::error(0, error.rule()));
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@add_field
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 4, name: 5 };
  (user.id + user.name) as i32
}
"#,
    );
    assert_eq!(runs("attribute-add-field", &source), 9);
}

#[test]
fn an_empty_replacement_removes_the_item() {
    let source = erase_case(
        r#"
@erase
struct Gone {
  id: u64,
}

func main() -> i32 {
  let gone = Gone { id: 1 };
  gone.id as i32
}
"#,
    );
    rejects(
        "attribute-empty-removal",
        &source,
        "E2002",
        "cannot find type `Gone`",
    );
}

#[test]
fn a_failed_output_leaves_the_item_untouched() {
    let source = format!(
        "{PRELUDE}use std::supermacro::Diagnostic;\nuse std::supermacro::failed;\n\n\
@supermacro(form = attribute)
func refuse(input: AttributeInput) -> Outcome<Items> {{
  let _ = input;
  failed(Diagnostic::error(0, \"the attribute refused this item\"))
}}

@refuse
struct Kept {{
  id: u64,
}}

func main() -> i32 {{
  let kept = Kept {{ id: 3 }};
  kept.id as i32
}}
"
    );
    let file = SourceFile::new("attribute-failed-output", &source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the refusal fails the build: {stderr}"
    );
    assert!(
        stderr.contains("the attribute refused this item"),
        "the macro's diagnostic is reported: {stderr}"
    );
    assert!(
        !stderr.contains("cannot find type `Kept`"),
        "the refused item stays declared: {stderr}"
    );
}

#[test]
fn the_argument_group_is_verbatim() {
    // The replacement is built around the annotated function's own name, so the
    // call in `main` resolves; the body records whether the group arrived whole.
    let source = builder_case(
        FUNC_BUILDER,
        r#"
@supermacro(form = attribute, capabilities(emit))
func from_arguments(input: AttributeInput) -> Outcome<Items> {
  let target = decl_of(input.target());
  let body = if input.arguments().len() == 1 { "{ 42 }" } else { "{ 0 }" };
  let builder = FuncBuilder::new(target.node().name());
  let _ = builder.return_type(quote_text("i32"));
  let _ = builder.body(quote_text(body));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return Outcome::Failed(Diagnostic::error(0, error.rule()));
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@from_arguments(42)
func answer() -> i32 {
  9
}

func main() -> i32 {
  answer()
}
"#,
    );
    assert_eq!(runs("attribute-arguments", &source), 42);
}

#[test]
fn the_target_excludes_the_invoking_attribute() {
    // The target is handed over without the attribute that owns the
    // replacement, so its attribute list is empty.
    let source = builder_case(
        FUNC_BUILDER,
        r#"
@supermacro(form = attribute, capabilities(emit))
func attribute_free(input: AttributeInput) -> Outcome<Items> {
  let target = decl_of(input.target());
  let body = if target.node().attributes().len() == 0 { "{ 0 }" } else { "{ 1 }" };
  let builder = FuncBuilder::new(target.node().name());
  let _ = builder.return_type(quote_text("i32"));
  let _ = builder.body(quote_text(body));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(error) => {
      return Outcome::Failed(Diagnostic::error(0, error.rule()));
    }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@attribute_free
func count() -> i32 {
  9
}

func main() -> i32 {
  count()
}
"#,
    );
    assert_eq!(runs("attribute-target-view", &source), 0);
}

#[test]
fn inert_attributes_survive() {
    // The `@deprecated` attribute is not the one being expanded, so it stays on
    // the target and the replacement carries it.
    let source = identity_case(
        r#"
@deprecated(since: "0.1.0")
@identity
struct Old {
  id: u64,
}

func main() -> i32 {
  let old = Old { id: 2 };
  old.id as i32
}
"#,
    );
    assert_eq!(runs("attribute-inert", &source), 2);
    let document = expand_json("attribute-inert-expand", &source);
    assert!(
        supermacro_printed(&document, "identity").contains("deprecated"),
        "the inert attribute is part of the target: {document}"
    );
}

#[test]
fn deprecated_survives() {
    // The legacy modifier is written in the target prefix, not in the attribute
    // list, and it survives the replacement the same way.
    let source = identity_case(
        r#"
@identity
deprecated(since: "0.2.0")
struct Legacy {
  id: u64,
}

func main() -> i32 {
  let legacy = Legacy { id: 5 };
  legacy.id as i32
}
"#,
    );
    assert_eq!(runs("attribute-deprecated", &source), 5);
    let document = expand_json("attribute-deprecated-expand", &source);
    assert!(
        supermacro_printed(&document, "identity").contains("deprecated"),
        "the legacy modifier is part of the target: {document}"
    );
}

#[test]
fn doc_comments_and_inner_comments_survive() {
    // The documentation is attached to the declaration the user wrote and moves
    // with it to the replacement; a second macro asks the compiler for the
    // definition's docs to prove the text is still there.
    let source = String::from(
        r#"
use std::supermacro::AttributeInput;
use std::supermacro::Def;
use std::supermacro::Expansion;
use std::supermacro::Expr;
use std::supermacro::Invocation;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::TyView;
use std::supermacro::decl_of;
use std::supermacro::items;
use std::supermacro::ok;
use std::supermacro::failed;
use std::supermacro::stream::TokenStream;
use std::supermacro::syntax::Node;
use std::supermacro::raw::token_quote_usize;
use core::option::Option;
use core::result::Result;

@supermacro(form = attribute, capabilities(emit))
func identity(input: AttributeInput) -> Outcome<Items> {
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}

@supermacro
func docs_present(input: Invocation) -> Outcome<Expr> {
  let view = TyView::cast(Node::parse(3, input.tokens()));
  let ty = match view.resolved() {
    Result::Ok(ty) => ty,
    Result::Err(_) => { return failed("the type did not resolve"); }
  };
  let def = match ty.def() {
    Option::Some(def) => def,
    Option::None => { return failed("the type has no definition"); }
  };
  if !def.has_docs() {
    return failed("the replacement lost the documentation");
  }
  if def.docs().as_bytes().len() == 0 {
    return failed("the documentation is empty");
  }
  ok(Expansion::of(TokenStream::from_handle(token_quote_usize(1))))
}

/// The user row.
///
/// Kept through the replacement.
@identity
public struct User {
  // The identifier the row is stored under.
  id: u64,
}

func main() -> i32 {
  docs_present!(User) as i32
}
"#,
    );
    assert_eq!(runs("attribute-docs", &source), 1);
}

#[test]
fn visibility_and_modifiers_survive() {
    let source = identity_case(
        r#"
@identity
public func visible() -> i32 {
  1
}

@identity
public const VALUE: i32 = 6;

func main() -> i32 {
  visible() + VALUE
}
"#,
    );
    assert_eq!(runs("attribute-visibility", &source), 7);
    let file = SourceFile::new("attribute-visibility-api", &source);
    let snapshot = file.api();
    let visible = snapshot
        .items
        .iter()
        .find(|item| item.name == "visible")
        .expect("the function is public");
    assert_eq!(visible.kind, "function");
    assert_eq!(visible.visibility, "public");
    let value = snapshot
        .items
        .iter()
        .find(|item| item.name == "VALUE")
        .expect("the constant is public");
    assert_eq!(value.kind, "const");
    assert_eq!(value.visibility, "public");
}

#[test]
fn re_emitting_a_struct_is_byte_identical() {
    let body = "struct Point { x: i32, y: i32 }";
    let source = identity_case(&format!(
        "\n@identity\n{body}\n\nfunc main() -> i32 {{ 0 }}\n"
    ));
    let document = expand_json("attribute-roundtrip-struct", &source);
    let reemitted = supermacro_printed(&document, "identity");
    let captured = declarative_printed(&declarative_capture("struct", "", body), "echo");
    assert_eq!(
        reemitted, captured,
        "the replacement is the canonical print of the same tokens"
    );
}

#[test]
fn re_emitting_an_enum_is_byte_identical() {
    let body = "enum Shape { Unit, Point { x: i32 } }";
    let source = identity_case(&format!(
        "\n@identity\n{body}\n\nfunc main() -> i32 {{ 0 }}\n"
    ));
    let document = expand_json("attribute-roundtrip-enum", &source);
    let reemitted = supermacro_printed(&document, "identity");
    let captured = declarative_printed(&declarative_capture("enum", "", body), "echo");
    assert_eq!(reemitted, captured);
}

#[test]
fn re_emitting_an_impl_is_byte_identical() {
    let body = "impl Point { func sum(self: *Point) -> i32 { self.x + self.y } }";
    let source = identity_case(&format!(
        "\nstruct Point {{ x: i32, y: i32 }}\n\n@identity\n{body}\n\nfunc main() -> i32 {{ 0 }}\n"
    ));
    let document = expand_json("attribute-roundtrip-impl", &source);
    let reemitted = supermacro_printed(&document, "identity");
    let captured = declarative_printed(
        &declarative_capture("impl", "struct Point { x: i32, y: i32 }", body),
        "echo",
    );
    assert_eq!(reemitted, captured);
}

/// Returns the expansion of `body` through a declarative item capture.
///
/// The capture is the reference spelling of the same tokens: it prints the
/// tokens the caller wrote without rebuilding them.
fn declarative_capture(kind: &str, prefix: &str, body: &str) -> serde_json::Value {
    let source = format!(
        "macro echo -> item {{ ($item:item) => {{ $item }} }}\n\n{prefix}\n\necho!({body});\n\nfunc main() -> i32 {{ 0 }}\n"
    );
    expand_json(&format!("attribute-capture-{kind}"), &source)
}

/// A definition that removes its target, used by the placement cases.
const EMPTY_MARK: &str = r#"
@supermacro(form = attribute, capabilities(emit))
func mark(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;

fn mark_case(body: &str) -> String {
    format!("{PRELUDE}{EMPTY_MARK}{body}")
}

fn plain_case(body: &str) -> String {
    format!("{PRELUDE}{body}")
}

#[test]
fn an_attribute_on_a_field_is_e2317() {
    let source = mark_case(
        r#"
struct Target {
  @mark
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-field",
        &source,
        "E2317",
        "`@mark` cannot annotate a field",
    );
}

#[test]
fn an_attribute_on_a_variant_is_e2317() {
    let source = mark_case(
        r#"
enum Choice {
  @mark
  First,
  Second,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-variant",
        &source,
        "E2317",
        "`@mark` cannot annotate an enum variant",
    );
}

#[test]
fn an_attribute_on_a_macro_definition_is_e2317() {
    let source = mark_case(
        r#"
@mark
macro twice -> expr { ($value:expr) => $value + $value; }

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-macro-definition",
        &source,
        "E2317",
        "`@mark` cannot annotate a macro definition",
    );
}

#[test]
fn two_custom_attributes_are_e2318() {
    let source = mark_case(
        r#"
@supermacro(form = attribute, capabilities(emit))
func second(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(token_empty()))
}

@mark
@second
struct Target {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-two",
        &source,
        "E2318",
        "more than one custom attribute annotates this item",
    );
}

#[test]
fn an_unknown_attribute_stays_e2119() {
    let source = plain_case(
        r#"
@missing
struct Target {
  id: u64,
}

func main() -> i32 {
  let target = Target { id: 1 };
  target.id as i32
}
"#,
    );
    let output = rejects(
        "attribute-unknown",
        &source,
        "E2119",
        "unknown attribute `@missing`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("cannot find type `Target`"),
        "an unknown attribute does not remove its declaration: {stderr}"
    );
}

#[test]
fn a_conditional_item_is_not_expanded() {
    let source = identity_case(
        r#"
@identity
@cfg(false)
struct Hidden {
  id: u64,
}

func main() -> i32 {
  3
}
"#,
    );
    assert_eq!(runs("attribute-conditional", &source), 3);
}

#[test]
fn a_test_item_is_not_expanded_outside_test_cfg() {
    let source = identity_case(
        r#"
@identity
@test
func checked() {
  let value = 1;
}

func main() -> i32 {
  4
}
"#,
    );
    assert_eq!(runs("attribute-test-cfg", &source), 4);
}

#[test]
fn generated_item_can_carry_an_attribute() {
    // The item call's output names the identity macro, so the second pass must
    // expand it before the declaration becomes visible.
    let source = identity_case(
        r#"
@supermacro(form = attribute, capabilities(emit))
func emit_attributed(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_lex("@identity struct Added { id: u64 }"))))
}

@emit_attributed
const PLACEHOLDER: i32 = 0;

func main() -> i32 {
  let added = Added { id: 5 };
  added.id as i32
}
"#,
    );
    assert_eq!(runs("attribute-generated-item", &source), 5);
}

#[test]
fn a_generated_module_is_rejected() {
    let source = identity_case(
        r#"
@supermacro(form = attribute, capabilities(emit))
func module_maker(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_lex("module inner;"))))
}

@module_maker
struct Placeholder {}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-generated-module",
        &source,
        "E2331",
        "a macro cannot generate a module",
    );
}

#[test]
fn a_generated_supermacro_is_rejected() {
    let source = identity_case(
        r#"
@supermacro(form = attribute, capabilities(emit))
func macro_maker(input: AttributeInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_lex(
    "@supermacro func nested(input: AttributeInput) -> Outcome<Items> {}",
  ))))
}

@macro_maker
struct Placeholder {}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-generated-macro",
        &source,
        "E2331",
        "a macro cannot generate a `@supermacro` declaration",
    );
}

#[test]
fn an_attribute_on_a_generated_declaration_is_rejected() {
    // A declarative macro re-emits the caller's tokens, so an item it produced
    // has no source range of its own for the attribute to hand over.
    let source = identity_case(
        r#"
macro pass -> item { ($name:ident) => { @identity struct $name { id: u64 } } }

pass!(Added);

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-generated-declaration",
        &source,
        "E2317",
        "cannot annotate a declaration another macro produced",
    );
}

#[test]
fn a_policy_denied_attribute_is_e2350() {
    let manifest = r#"
[package]
name = "demo"
version = "0.1.0"
edition = "2026"
macros = true

[macro-policy.main]
deny = ["emit"]
"#;
    let source = identity_case(
        r#"
@identity
struct Target {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let package = Package::new("attribute-policy", manifest, &source);
    let output = package.build();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the build is refused: {stderr}"
    );
    assert!(stderr.contains("error[E2350]"), "expected E2350: {stderr}");
    assert!(
        stderr.contains("denies the `emit` capability"),
        "the denial names the capability: {stderr}"
    );
}

#[test]
fn an_attribute_budget_is_charged() {
    let source = identity_case(
        r#"
@supermacro(form = attribute, capabilities(emit), budget(steps = 1))
func tiny(input: AttributeInput) -> Outcome<Items> {
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}

@tiny
struct Target {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "attribute-budget",
        &source,
        "E2321",
        "the step budget of 1 was exhausted",
    );
}

#[test]
fn the_record_has_form_and_target_fingerprint() {
    let source = identity_case(
        r#"
@identity
struct Target {
  id: u64,
}

@identity
struct Other {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let document = expand_json("attribute-record", &source);
    let records: Vec<&serde_json::Value> = document["records"]
        .as_array()
        .expect("records")
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .collect();
    assert_eq!(records.len(), 2, "one record per attribute: {document}");
    for record in &records {
        assert_eq!(record["form"], "attribute");
        let target = record["target"].as_str().expect("target is a string");
        assert_ne!(
            target, "00000000000000000000000000000000",
            "the target fingerprint is recorded: {record}"
        );
        assert!(
            record["cost"]["steps"].as_u64().unwrap_or(0) > 0,
            "the run cost is charged: {record}"
        );
        assert_eq!(
            record["depth"], 0,
            "a top-level call has no enclosing expansion: {record}"
        );
    }
    assert_ne!(
        records[0]["target"], records[1]["target"],
        "two items have two targets: {document}"
    );
}
