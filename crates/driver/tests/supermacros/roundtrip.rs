//! Round trips across the attribute and derive stages.
//!
//! The pass is a fixed point: an attribute replacement feeds the derive group,
//! the group appends after its target, and helper attributes survive the
//! re-emission that binds the two.

use super::derive::{PRELUDE, expand_json, runs};

/// Composes a case from the shared imports, `definitions`, and `body`.
fn case(definitions: &str, body: &str) -> String {
    format!("{PRELUDE}{definitions}{body}")
}

/// The identity attribute re-emits its target unchanged.
const IDENTITY: &str = r#"
@supermacro(form = attribute, capabilities(emit))
func identity(input: AttributeInput) -> Outcome<Items> {
  let list = items();
  let _ = list.push(decl_of(input.target()));
  ok(Expansion::of(list.to_tokens()))
}
"#;

/// A derive that adds `probe` to `User`.
const PROBE: &str = r#"
@supermacro(form = derive, capabilities(emit))
func probe(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  let builder = ImplBuilder::new(quote_text("User"));
  let _ = builder.self_type(quote_text("User"));
  let _ = builder.item(quote_text("func probe(self: *User) -> i32 { 5 }"));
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

#[test]
fn derive_appends_without_touching_the_target() {
    let source = case(
        PROBE,
        r#"
@derive(probe)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe()
}
"#,
    );
    assert_eq!(runs("roundtrip-append", &source), 5);

    let document = expand_json("roundtrip-append", &source);
    let records = document["records"].as_array().expect("records");
    assert_eq!(records.len(), 1, "{document}");
    let printed = records[0]["printed"].as_str().expect("printed");
    assert!(
        printed.contains("impl User") && !printed.contains("struct User"),
        "the derive emitted only its impl: {printed}"
    );
}

#[test]
fn attribute_then_derive_is_stable() {
    // One attribute and one derive: the attribute replaces the item, the group
    // runs on the replacement, and the program keeps the declared name.
    let definitions = format!("{IDENTITY}{PROBE}");
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(
            &definitions,
            r#"
@identity
@derive(probe)
struct User {
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe()
}
"#
        )
    );
    assert_eq!(runs("roundtrip-stable", &source), 5);

    let document = expand_json("roundtrip-stable", &source);
    let records = document["records"].as_array().expect("records");
    assert_eq!(
        records.len(),
        2,
        "one attribute record and one derive record: {document}"
    );
}

#[test]
fn re_emitting_a_target_with_helpers_is_identical() {
    // The attribute hands the item over with its helper attribute intact; the
    // group then claims the helper from the re-emitted tokens.
    let definitions = format!(
        r#"
@supermacro(form = derive, helper(skip), capabilities(emit))
func probe(input: DeriveInput) -> Outcome<Items> {{
  if input.helpers(MemberRef::Field(0)).len() != 1 {{
    return failed("the re-emitted target lost its helper");
  }}
  let builder = ImplBuilder::new(quote_text("User"));
  let _ = builder.self_type(quote_text("User"));
  let _ = builder.item(quote_text("func probe(self: *User) -> i32 {{ 6 }}"));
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
{IDENTITY}"#
    );
    let source = format!(
        "use std::supermacro::AttributeInput;\nuse std::supermacro::decl_of;\n{}",
        case(
            &definitions,
            r#"
@identity
@derive(probe)
struct User {
  @skip
  id: u64,
}

func main() -> i32 {
  let user = User { id: 1 };
  user.probe()
}
"#
        )
    );
    assert_eq!(runs("roundtrip-helpers", &source), 6);
}
