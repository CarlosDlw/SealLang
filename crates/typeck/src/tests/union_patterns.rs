//! Union patterns: one named field, irrefutability, guards, and exhaustiveness.

use seal_hir::ExprKind;

use super::support::{Fixture, check_clean, first_binding, function, tail, ty_text_with};

#[test]
fn a_binding_pattern_names_the_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 7u32 }; \
           match value { Value { integer } => integer } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_pattern_must_name_exactly_one_field() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() { let value = Value { integer: 1u32 }; \
           match value { Value { } => 1, } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2115", "names 0 field(s)");

    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() { let value = Value { integer: 1u32 }; \
           match value { Value { integer, float } => 1, } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2115", "names 2 field(s)");
}

#[test]
fn a_union_pattern_cannot_use_rest() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() { let value = Value { integer: 1u32 }; \
           match value { Value { .. } => 1, } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2115", "cannot use `..`");
}

#[test]
fn an_unknown_pattern_field_is_rejected() {
    let fixture = Fixture::new(
        "union Value { integer: u32 } \
         func main() { let value = Value { integer: 1u32 }; \
           match value { Value { missing } => 1, } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2046", "no field");
}

#[test]
fn a_duplicate_pattern_field_is_rejected() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() { let value = Value { integer: 1u32 }; \
           match value { Value { integer, integer: other } => 1, } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2047", "is matched twice");
}

#[test]
fn a_binding_pattern_reads_an_inactive_field_only_in_unsafe() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() -> f32 { \
           let value = Value { integer: 1u32 }; \
           match value { Value { float } => float } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect(
        "E3110",
        "matching `float` requires an `unsafe` block, because the active field is `integer`",
    );

    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> f32 { \
           let value = Value { integer: 1u32 }; \
           unsafe { match value { Value { float } => float } } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_literal_pattern_is_refutable_and_needs_a_wildcard() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           match value { Value { integer: 1u32 } => 1u32 } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3032", "not covered");

    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           match value { \
             Value { integer: 1u32 } => 1u32, \
             _ => 0u32, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_binding_pattern_is_irrefutable_without_a_wildcard() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           let matched = if let Value { integer } = value { integer } else { 0u32 }; \
           matched \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn if_let_and_while_let_accept_union_patterns() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           if let Value { integer } = value { \
             let mut total = integer; \
             while let Value { integer } = value { total = total + integer; } \
             total \
           } else { 0u32 } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_for_loop_element_has_no_proven_active_field() {
    // A value received from an iteration is an unknown source (D7), so the
    // pattern needs `unsafe` even when every element of the literal is known.
    let fixture = Fixture::new(
        "union Value { integer: u32 } \
         impl Copy for Value {} \
         func main() -> u32 { \
           let values = [Value { integer: 20u32 }, Value { integer: 22u32 }]; \
           let mut total = 0u32; \
           for Value { integer } in values { total += integer; } \
           total \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "the active field is unknown");
}

#[test]
fn a_for_loop_pattern_is_accepted_inside_unsafe() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32 } \
         impl Copy for Value {} \
         func main() -> u32 { \
           let values = [Value { integer: 20u32 }, Value { integer: 22u32 }]; \
           let mut total = 0u32; \
           unsafe { \
             for Value { integer } in values { total += integer; } \
           } \
           total \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_guard_can_read_the_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           match value { \
             Value { integer } if integer > 0u32 => integer, \
             _ => 0u32, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_nested_union_pattern_checks_each_active_field() {
    let (fixture, _, _) = check_clean(
        "union Inner { value: u32 } \
         union Outer { inner: Inner, tag: u32 } \
         func main() -> u32 { \
           let outer = Outer { inner: Inner { value: 5u32 } }; \
           match outer { Outer { inner: Inner { value } } => value } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_nested_union_pattern_reports_the_inactive_inner_field() {
    let fixture = Fixture::new(
        "union Inner { value: u32, other: f32 } \
         union Outer { inner: Inner, tag: u32 } \
         func main() -> f32 { \
           let outer = Outer { inner: Inner { value: 5u32 } }; \
           match outer { Outer { inner: Inner { other } } => other } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect(
        "E3110",
        "matching `other` requires an `unsafe` block, because the active field is `value`",
    );
}

#[test]
fn a_pattern_through_a_reference_cannot_prove_the_active_field() {
    // A shared reference hides the construction that selected the field, so
    // the proof is unavailable and the match needs `unsafe`.
    let fixture = Fixture::new(
        "union Value { integer: u32 } \
         func main(value: *Value) -> u32 { \
           match value { Value { integer } => integer } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "the active field is unknown");

    let (fixture, _, _) = check_clean(
        "union Value { integer: u32 } \
         func main(value: *Value) -> u32 { \
           unsafe { match value { Value { integer } => integer } } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn matching_an_inactive_field_through_a_reference_requires_unsafe() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main(value: *Value) -> f32 { \
           match value { Value { float } => float } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "the active field is unknown");
}

#[test]
fn a_non_copy_union_field_binds_by_reference_inside_unsafe() {
    let (fixture, hir, results) = check_clean(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         func read(value: *Value) -> u32 { \
           unsafe { match value { Value { pair } => (*pair).x } } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let ExprKind::Unsafe { block } = body.expr(tail(body)).kind else {
        panic!("the function body is an unsafe block");
    };
    let matched = body.block(block).tail.expect("the unsafe block has a tail");
    let ExprKind::Match { arms, .. } = &body.expr(matched).kind else {
        panic!("the unsafe block matches the value");
    };
    let binding = first_binding(body, arms[0].pattern).expect("the field binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Pair"
    );
}

#[test]
fn moving_a_non_copy_field_through_a_pattern_moves_the_union() {
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           match value { Value { pair } => pair } \
           let again = value; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`value` was moved");
}

#[test]
fn union_active_facts_survive_a_by_value_binding() {
    let (fixture, _, _) = check_clean(
        "union Inner { value: u32, other: u32 } \
         union Outer { inner: Inner, tag: u32 } \
         func main() -> u32 { \
           let outer = Outer { inner: Inner { value: 5u32 } }; \
           match outer { \
             Outer { inner } => match inner { Inner { value } => value } \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_loop_that_changes_a_union_clears_a_pattern_proof() {
    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main(flag: bool) -> u32 { \
           let mut value = Value { integer: 1u32 }; \
           while flag { \
             match value { Value { integer } => { let _ = integer; } } \
             value = Value { float: 2.0f32 }; \
           } \
           match value { Value { integer } => integer } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "the active field is unknown");
}
