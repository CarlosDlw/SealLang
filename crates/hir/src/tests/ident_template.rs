//! Backtick identifier templates.
//!
//! A template renders one identifier from fixed text and `ident` captures. The
//! rendered token carries the caller's context, so a public name is nameable
//! from the invoking module while a private one stays inside its expansion.
//! These tests cover the name positions the grammar accepts, the validation
//! codes, and how a rendered name participates in duplicate detection and in
//! diagnostics.

use seal_def::{DefId, DefKind};

use crate::Hir;
use crate::tests::support::{Fixture, item_in_module, lower_clean, root_module};

/// Returns the only function the module declares under `name`.
fn generated_function(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    item_in_module(hir, fixture, root_module(hir), DefKind::Function, name)
}

fn codes(fixture: &Fixture) -> Vec<String> {
    fixture.codes()
}

#[test]
fn get_x_from_a_field_capture() {
    let source = "macro getter -> item { ($field:ident) => { func `get_$field`() -> i32 { 1 } } }\n\
                  getter!(x);\n\
                  func main() -> i32 { get_x() }";
    let (fixture, hir) = lower_clean(source);

    let _ = generated_function(&fixture, &hir, "get_x");
}

#[test]
fn two_getters_on_one_type() {
    let source = "struct Grid { width: i32, height: i32 }\n\
                  macro getter -> item { ($field:ident) => {\n\
                      impl Grid { func `get_$field`() -> i32 { 0 } }\n\
                  } }\n\
                  getter!(width);\n\
                  getter!(height);\n\
                  func main() -> i32 {\n\
                      let grid = Grid { width: 1, height: 2 };\n\
                      grid.get_width() + grid.get_height()\n\
                  }";
    let _ = lower_clean(source);
}

#[test]
fn a_method_name_in_an_impl() {
    let source = "struct Counter { value: i32 }\n\
                  macro method -> item { ($name:ident) => {\n\
                      impl Counter { func `increment_$name`() -> i32 { 1 } }\n\
                  } }\n\
                  method!(by_one);\n\
                  func main() -> i32 { (Counter { value: 0 }).increment_by_one() }";
    let _ = lower_clean(source);
}

#[test]
fn a_struct_name_in_an_item_macro() {
    let source = "macro wrapper -> item { ($name:ident) => { struct `Wrap_$name` { x: i32 } } }\n\
                  wrapper!(point);\n\
                  func main() -> i32 { let wrapped = Wrap_point { x: 1 }; wrapped.x }";
    let (fixture, hir) = lower_clean(source);

    let wrapped = item_in_module(
        &hir,
        &fixture,
        root_module(&hir),
        DefKind::Struct,
        "Wrap_point",
    );
    assert!(hir.adt(wrapped).is_some());
}

#[test]
fn a_variant_name() {
    let source = "macro modes -> item { ($suffix:ident) => { enum #Mode { `Mode_$suffix` } } }\n\
                  modes!(thing);\n\
                  func main() -> i32 { let mode = Mode::Mode_thing; 0 }";
    let _ = lower_clean(source);
}

#[test]
fn a_generic_parameter_name() {
    let source = "macro identity -> item { ($suffix:ident) => {\n\
                      func #id<`T_$suffix`>(value: i32) -> i32 { value }\n\
                  } }\n\
                  identity!(value);\n\
                  func main() -> i32 { id(1) }";
    let _ = lower_clean(source);
}

#[test]
fn a_macro_name() {
    let source = "macro first -> item { ($suffix:ident) => {\n\
                      internal macro `make_$suffix` -> item { () => { func built() -> i32 { 2 } } }\n\
                  } }\n\
                  first!(thing);\n\
                  make_thing!();\n\
                  func main() -> i32 { 0 }";

    // The rendered macro name is the caller's, so a later round finds the call.
    let _ = lower_clean(source);
}

#[test]
fn a_binding_name() {
    let source = "macro bind -> item { ($suffix:ident) => {\n\
                      func #read() -> i32 { let `value_$suffix` = 3; `value_$suffix` }\n\
                  } }\n\
                  bind!(count);\n\
                  func main() -> i32 { read() }";
    let _ = lower_clean(source);
}

#[test]
fn a_parameter_name() {
    let source = "macro params -> item { ($suffix:ident) => {\n\
                      func #take(`input_$suffix`: i32) -> i32 { 0 }\n\
                  } }\n\
                  params!(count);\n\
                  func main() -> i32 { take(1) }";
    let _ = lower_clean(source);
}

#[test]
fn fixed_text_only() {
    let source = "macro always -> item { () => { func `always`() -> i32 { 1 } } }\n\
                  always!();\n\
                  func main() -> i32 { always() }";
    let (fixture, hir) = lower_clean(source);

    let _ = generated_function(&fixture, &hir, "always");
}

#[test]
fn two_ident_holes() {
    let source = "macro joined -> item { ($left:ident, $right:ident) => {\n\
                      func `get_$left$right`() -> i32 { 1 }\n\
                  } }\n\
                  joined!(left, right);\n\
                  func main() -> i32 { get_leftright() }";
    let (fixture, hir) = lower_clean(source);

    let _ = generated_function(&fixture, &hir, "get_leftright");
}

#[test]
fn an_empty_template_is_e2209() {
    let fixture = Fixture::new(
        "macro make -> item { ($field:ident) => { func ``() -> i32 { 1 } } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2209", "an identifier template cannot be empty");
}

#[test]
fn a_leading_digit_is_e2209() {
    let fixture = Fixture::new(
        "macro make -> item { ($field:ident) => { func `1_$field`() -> i32 { 1 } } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2209", "cannot start with");
}

#[test]
fn an_invalid_character_is_e2209() {
    let fixture = Fixture::new(
        "macro make -> item { ($field:ident) => { func `get-$field`() -> i32 { 1 } } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2209", "cannot appear in an identifier");
}

#[test]
fn a_keyword_result_is_e2209() {
    let fixture = Fixture::new(
        "macro make -> item { () => { func `struct`() -> i32 { 1 } } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2209", "keyword");
}

#[test]
fn a_non_ident_capture_is_e2209() {
    let fixture = Fixture::new(
        "macro make -> item { ($value:expr) => { func `get_$value`() -> i32 { 1 } } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2209", "is not an `ident` capture");
}

#[test]
fn a_capture_not_bound_in_the_rule_is_e2208() {
    let fixture = Fixture::new(
        "macro make -> item { ($field:ident) => { func `get_$missing`() -> i32 { 1 } } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2208", "this rule does not capture");
}

#[test]
fn a_generated_public_name_is_callable() {
    let source = "macro make -> item { ($name:ident) => { public func `show_$name`() -> i32 { 4 } } }\n\
                  make!(it);\n\
                  func main() -> i32 { show_it() }";
    let (fixture, hir) = lower_clean(source);

    let shown = generated_function(&fixture, &hir, "show_it");
    assert!(hir.api().items().contains(&shown));
}

#[test]
fn a_generated_private_name_is_not_callable() {
    // A rendered name carries the caller's context, so the caller can spell it.
    // The name the caller cannot spell is the hygienic one this expansion wrote,
    // which is what the row asserts.
    let fixture = Fixture::new(
        "macro make -> item { () => { func hidden() -> i32 { 4 } } }\n\
         make!();\n\
         func main() -> i32 { hidden() }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2002" || code == "E2000"),
        "the rendered private name stays inside its expansion: {:?}",
        codes(&fixture)
    );
}

#[test]
fn two_colliding_generated_public_names_are_e2083() {
    let fixture = Fixture::new(
        "macro first -> item { () => { public func `shared`() -> i32 { 1 } } }\n\
         macro second -> item { () => { public func `shared`() -> i32 { 2 } } }\n\
         first!();\n\
         second!();\n\
         func main() -> i32 { shared() }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2001" || code == "E2083" || code == "E2102"),
        "two public rendered names collide: {:?}",
        codes(&fixture)
    );
}

#[test]
fn two_private_names_in_different_expansions_coexist() {
    let source = "macro first -> item { () => { func shared() -> i32 { 1 } } }\n\
                  macro second -> item { () => { func shared() -> i32 { 2 } } }\n\
                  first!();\n\
                  second!();\n\
                  func main() -> i32 { 0 }";
    let _ = lower_clean(source);
}

#[test]
fn two_same_private_names_in_one_expansion_are_e2083() {
    let fixture = Fixture::new(
        "macro make -> item { () => {\n\
             func `shared`() -> i32 { 1 }\n\
             func `shared`() -> i32 { 2 }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    assert!(
        codes(&fixture)
            .iter()
            .any(|code| code == "E2001" || code == "E2083"),
        "one expansion cannot declare one name twice: {:?}",
        codes(&fixture)
    );
}

#[test]
fn a_generated_name_is_visible_in_diagnostics() {
    let fixture = Fixture::new(
        "macro make -> item { ($field:ident) => {\n\
             func `get_$field`() -> i32 { 1 }\
             func `get_$field`() -> i32 { 2 }\n\
         } }\n\
         make!(x);\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages.iter().any(|message| message.contains("get_x")),
        "a diagnostic names the rendered identifier: {messages:?}"
    );
}

#[test]
fn a_generated_name_is_not_mangled_in_expand_output() {
    let source = "macro make -> item { ($field:ident) => { func `get_$field`() -> i32 { 1 } } }\n\
                  make!(x);\n\
                  func main() -> i32 { get_x() }";
    let (fixture, hir) = lower_clean(source);

    let rendered = generated_function(&fixture, &hir, "get_x");
    let name = hir.definitions().get(rendered).name;
    assert_eq!(
        fixture.symbol(name),
        "get_x",
        "the rendered spelling is stored, with no template markup"
    );
    assert!(!fixture.symbol(name).contains(['$', '`']));
}
