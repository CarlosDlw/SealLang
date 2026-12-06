//! Helper attributes: declaration, positional claims, arguments, and warnings.
//!
//! A derive group owns the helpers its derives declare. Each case proves one
//! rule with a derive written in Seal: the helper reaches the macro, lands at
//! the right member, or is refused with the diagnostic that explains why.

use std::process::Command;

use super::derive::{PRELUDE, expand_json, rejects, runs};
use super::support::SourceFile;

/// Composes a case from the shared imports, `definitions`, and `body`.
fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{definitions}{body}")
}

/// A derive that requires exactly one `skip` helper at field 0.
const FIELD_SKIP: &str = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let field = input.helpers(MemberRef::Field(0));
  if field.len() != 1 {
    return failed("the field helper is missing");
  }
  if field.at(0).path().tokens().at(0).text() != "skip" {
    return failed("the field helper has the wrong path");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;

/// Type-checks `source` and returns stderr, requiring success.
fn checking(name: &str, source: &str) -> String {
    let file = SourceFile::new(name, source);
    let output = file.check();
    assert!(
        output.status.success(),
        "{name}: the program was refused:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_member_helper_is_claimed() {
    let source = case(
        FIELD_SKIP,
        r#"
@derive(check)
struct User {
  @skip
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-member", &source), 0);
}

#[test]
fn an_item_helper_is_claimed() {
    let definitions = r#"
@supermacro(form = derive, helper(@tag), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let item = input.helpers(MemberRef::Item());
  if item.len() != 1 {
    return failed("the item helper is missing");
  }
  if item.at(0).path().tokens().at(0).text() != "tag" {
    return failed("the item helper has the wrong path");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@tag
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-item", &source), 0);
}

#[test]
fn helper_arguments_are_verbatim() {
    let definitions = r#"
@supermacro(form = derive, helper(@tag), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let item = input.helpers(MemberRef::Item());
  if item.len() != 1 {
    return failed("the item helper is missing");
  }
  let arguments = item.at(0).arguments();
  if arguments.len() != 5 {
    return failed("the helper lost an argument");
  }
  if arguments.at(0).text() != "a" || arguments.at(4).text() != "c" {
    return failed("the helper changed its arguments");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@tag(a, b, c)
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-arguments", &source), 0);
}

#[test]
fn a_helper_on_the_wrong_position_is_e2319() {
    // `tag` is declared for the annotated type, not for a field.
    let definitions = r#"
@supermacro(form = derive, helper(@tag), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
struct User {
  @tag
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "helper-wrong-position",
        &source,
        "E2319",
        "decorates the annotated type, not a member",
    );
}

#[test]
fn an_undeclared_helper_is_e2119_with_a_suggestion() {
    let source = case(
        FIELD_SKIP,
        r#"
@derive(check)
struct User {
  @tag
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let output = rejects(
        "helper-undeclared",
        &source,
        "E2119",
        "unknown attribute `@tag`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("known attributes are"),
        "the refusal suggests the known attributes: {stderr}"
    );
}

#[test]
fn a_helper_named_after_a_builtin_is_e2302() {
    let definitions = r#"
@supermacro(form = derive, helper(deprecated), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "helper-builtin",
        &source,
        "E2302",
        "is a built-in attribute and cannot be a helper",
    );
}

#[test]
fn a_helper_named_after_a_macro_is_e2302() {
    let definitions = r#"
macro skip -> item {
  () => {
    const UNUSED: i32 = 0;
  }
}

@supermacro(form = derive, helper(skip), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects("helper-macro", &source, "E2302", "is also a macro in scope");
}

#[test]
fn two_derives_claim_one_helper_and_both_see_it() {
    // The group's union owns the helper: each derive claims it for itself, and
    // neither hides it from the other.
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func first(input: DeriveInput) -> Outcome<Items> {
  if input.helpers(MemberRef::Field(0)).len() != 1 {
    return failed("the first derive did not see the helper");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro(form = derive, helper(skip), capabilities(emit))
func second(input: DeriveInput) -> Outcome<Items> {
  if input.helpers(MemberRef::Field(0)).len() != 1 {
    return failed("the second derive did not see the helper");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(first, second)
struct User {
  @skip
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-shared", &source), 0);

    let document = expand_json("helper-shared", &source);
    let records = document["records"].as_array().expect("records");
    assert_eq!(records.len(), 2, "both derives ran: {document}");
}

#[test]
fn a_helper_of_a_non_expanding_macro_is_e2119() {
    // `tag` belongs to `other`, which is not in the group: `check` never
    // declares it, so the attribute is unknown to this target.
    let definitions = r#"
@supermacro(form = derive, helper(tag), capabilities(emit))
func other(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro(form = derive, capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@tag
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "helper-other-group",
        &source,
        "E2119",
        "unknown attribute `@tag`",
    );
}

#[test]
fn a_helper_is_not_visible_outside_the_target() {
    let source = case(
        FIELD_SKIP,
        r#"
@derive(check)
struct Member {
  @skip
  id: u64,
}

struct Other {
  @skip
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    rejects(
        "helper-outside",
        &source,
        "E2119",
        "unknown attribute `@skip`",
    );
}

#[test]
fn an_unused_declared_helper_warns_once() {
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let stderr = checking("helper-unused", &source);
    let warnings = stderr.matches("warning[unused_helper]").count();
    assert_eq!(warnings, 1, "the unused helper warns once: {stderr}");
    assert!(
        stderr.contains("is declared but never used"),
        "the warning names the declaration: {stderr}"
    );
}

#[test]
fn a_helper_on_a_variant_is_exposed_as_variant() {
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  if input.helpers(MemberRef::Variant(0)).len() != 0 {
    return failed("the first variant carries a helper");
  }
  let variant = input.helpers(MemberRef::Variant(1));
  if variant.len() != 1 {
    return failed("the variant helper is missing");
  }
  if variant.at(0).path().tokens().at(0).text() != "skip" {
    return failed("the variant helper has the wrong path");
  }
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
enum Shape {
  Dot,
  @skip
  Circle(u64),
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-variant", &source), 0);
}

#[test]
fn a_helper_on_a_union_field_is_exposed_as_field() {
    let source = case(
        FIELD_SKIP,
        r#"
@derive(check)
union Bits {
  @skip
  integer: u64,
  float: f64,
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(runs("helper-union", &source), 0);
}

#[test]
fn an_unclaimed_helper_warning_names_every_macro() {
    // Two derives declare the same unused helper: each declaration warns, once.
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func first(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}

@supermacro(form = derive, helper(skip), capabilities(emit))
func second(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(first, second)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let stderr = checking("helper-unused-two", &source);
    let warnings = stderr.matches("warning[unused_helper]").count();
    assert_eq!(warnings, 2, "each declaration warns once: {stderr}");
}

#[test]
fn the_derived_impl_runs_with_a_claimed_helper() {
    // The helper is removed from the macro's view, so the impl the derive builds
    // does not copy it onto the generated method.
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func probe(input: DeriveInput) -> Outcome<Items> {
  if input.helpers(MemberRef::Field(0)).len() != 1 {
    return failed("the field helper is missing");
  }
  let builder = ImplBuilder::new(quote_text("User"));
  let _ = builder.self_type(quote_text("User"));
  let _ = builder.item(quote_text("func probe(self: *User) -> i32 { 4 }"));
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
    assert_eq!(runs("helper-impl", &source), 4);
}

#[test]
fn helper_warnings_do_not_block_the_build() {
    let definitions = r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func check(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  ok(Expansion::of(TokenStream::from_handle(token_empty())))
}
"#;
    let source = case(
        definitions,
        r#"
@derive(check)
struct User {
  id: u64,
}

func main() -> i32 {
  0
}
"#,
    );
    let file = SourceFile::new("helper-warning-exit", &source);
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("check")
        .arg(file.path())
        .output()
        .expect("the compiler runs");
    assert!(
        output.status.success(),
        "a warning is not an error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
