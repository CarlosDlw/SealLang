//! User-facing diagnostics for `union` declarations and uses.
//!
//! Each case pins the stable error code and message a user sees on the command
//! line, so a diagnostic that changes wording or stops firing fails here.

mod support;

use support::{SourceFile, reject};

#[test]
fn an_extern_union_is_e1015() {
    reject(
        "extern-union",
        "extern union Value {\n  a: u32,\n}\n\nfunc main() {}\n",
        "E1015",
        "`extern union` is not a native union declaration",
    );
}

#[test]
fn a_union_without_fields_is_e2110() {
    reject(
        "union-no-fields",
        "union Empty {}\n\nfunc main() {}\n",
        "E2110",
        "declares no fields",
    );
}

#[test]
fn a_union_literal_with_two_fields_is_e2111() {
    reject(
        "union-literal-two-fields",
        "union Value {\n  a: u32,\n  b: u32,\n}\n\n\
         func main() {\n  let value = Value { a: 1u32, b: 2u32 };\n}\n",
        "E2111",
        "initializes 2 field(s), but a union literal initializes exactly one",
    );
}

#[test]
fn a_union_field_that_may_run_a_destructor_is_e2112() {
    reject(
        "union-droppable-field",
        "struct Pair {\n  x: u32,\n}\n\n\
         impl Drop for Pair {\n  func drop(self: *mut Pair) {}\n}\n\n\
         union Value {\n  pair: Pair,\n}\n\nfunc main() {}\n",
        "E2112",
        "may run a destructor",
    );
}

#[test]
fn moving_a_field_out_of_a_dropping_union_is_e2114() {
    reject(
        "union-move-from-drop",
        "struct Pair {\n  x: u32,\n}\n\n\
         union Value {\n  pair: Pair,\n  tag: u32,\n}\n\n\
         impl Drop for Value {\n  func drop(self: *mut Value) {}\n}\n\n\
         func main() {\n  let value = Value { pair: Pair { x: 1u32 } };\n\
           let pair = unsafe { value.pair };\n  drop(pair);\n}\n",
        "E2114",
        "cannot move `value.pair` out of the union `Value`, which implements `Drop`",
    );
}

#[test]
fn a_union_pattern_naming_no_field_is_e2115() {
    reject(
        "union-pattern-empty",
        "union Value {\n  a: u32,\n  b: u32,\n}\n\n\
         func main() {\n  let value = Value { a: 1u32 };\n\
           let picked = unsafe {\n    match value {\n      Value {} => 0u32,\n    }\n  };\n}\n",
        "E2115",
        "names 0 field(s)",
    );
}

#[test]
fn a_union_pattern_with_a_rest_is_e2115() {
    reject(
        "union-pattern-rest",
        "union Value {\n  a: u32,\n  b: u32,\n}\n\n\
         func main() {\n  let value = Value { a: 1u32 };\n\
           let picked = unsafe {\n    match value {\n      Value { .. } => 0u32,\n    }\n  };\n}\n",
        "E2115",
        "cannot use `..`",
    );
}

#[test]
fn reading_an_unproven_union_field_is_e3110() {
    reject(
        "union-read-unproven",
        "union Value {\n  a: u32,\n  b: u32,\n}\n\n\
         func main() -> u32 {\n  let value = Value { a: 1u32 };\n  value.b\n}\n",
        "E3110",
        "cannot read `value.b` without an `unsafe` block",
    );
}

#[test]
fn a_constant_reading_an_inactive_field_is_e4037() {
    reject(
        "union-const-inactive",
        "union Value {\n  a: u32,\n  b: u32,\n}\n\n\
         const SLOT: Value = Value { a: 1u32 };\n\
         const WRONG: u32 = unsafe { SLOT.b };\n\nfunc main() {}\n",
        "E4037",
        "a constant reads the union field `b`, but `a` is the active field",
    );
}

#[test]
fn unsafe_on_a_union_declaration_is_e3071() {
    reject(
        "union-unsafe-declaration",
        "unsafe union Value {\n  a: u32,\n}\n\nfunc main() {}\n",
        "E3071",
        "`unsafe` applies only to functions",
    );
}

#[test]
fn a_union_across_a_c_boundary_is_e3084() {
    reject(
        "union-c-abi",
        "union Value {\n  a: u32,\n}\n\n\
         extern \"c\" {\n  func take(value: Value);\n}\n\nfunc main() {}\n",
        "E3084",
        "a native union has no declared C ABI",
    );
}

#[test]
fn a_repeated_union_field_name_is_e2006() {
    reject(
        "union-duplicate-field",
        "union Value {\n  a: u32,\n  a: u32,\n}\n\nfunc main() {}\n",
        "E2006",
        "is declared twice",
    );
}

#[test]
fn a_complete_union_program_passes_the_front_end() {
    let file = SourceFile::new(
        "union-accepted",
        "union Value {\n  a: u32,\n  b: f32,\n}\n\n\
         impl Copy for Value {}\n\n\
         func main() -> u32 {\n\
           let mut value = Value { a: 1u32 };\n\
           value.b = 2.5f32;\n\
           let bits = unsafe { value.a };\n\
           if value_allows(bits) { 0u32 } else { bits }\n\
         }\n\n\
         func value_allows(bits: u32) -> bool {\n  bits != 0u32\n}\n",
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "the program was rejected: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
