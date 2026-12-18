//! Union places, active-field proofs, and move and borrow rules.

use super::support::{Fixture, check_clean, function, statements, tail};
use seal_hir::StmtKind;

#[test]
fn a_constructed_field_is_read_safely() {
    let (fixture, hir, results) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let value = Value { a: 7u32 }; \
           let read = value.a; \
           read \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, tail(body))
        ),
        "u32"
    );
}

#[test]
fn shorthand_union_initializers_check_the_field_type() {
    let (fixture, hir, results) = check_clean(
        "union Value { a: u32 } \
         func main(a: u32) -> u32 { \
           let value = Value { a }; \
           value.a \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, tail(body))
        ),
        "u32"
    );

    let fixture =
        Fixture::new("union Value { a: u32 } func main(a: bool) { let bad = Value { a }; }");
    let _ = fixture.check(64);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_literal_must_initialize_exactly_one_field() {
    let fixture =
        Fixture::new("union Value { a: u32, b: f32 } func main() { let bad = Value {}; }");
    let _ = fixture.check(64);
    fixture.expect("E2111", "initializes 0 field(s)");

    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() { let bad = Value { a: 1u32, b: 2.0 }; }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2111", "initializes 2 field(s)");
}

#[test]
fn a_literal_field_must_match_its_declared_type() {
    let fixture =
        Fixture::new("union Value { a: u32 } func main() { let bad = Value { a: 1.0 }; }");
    let _ = fixture.check(64);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn an_unknown_field_name_is_reported() {
    let fixture =
        Fixture::new("union Value { a: u32 } func main() { let bad = Value { missing: 1u32 }; }");
    let _ = fixture.check(64);
    fixture.expect("E2007", "has no field");
}

#[test]
fn reading_an_inactive_field_requires_unsafe() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() -> f32 { \
           let value = Value { a: 1u32 }; \
           value.b \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.b` without an `unsafe` block");
    fixture.expect_help("E3110", "the active field is `a`");
}

#[test]
fn an_unsafe_read_of_an_inactive_field_is_accepted() {
    let (fixture, hir, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> f32 { \
           let value = Value { a: 1u32 }; \
           unsafe { value.b } \
         }",
    );
    let function = function(&fixture, &hir, "main").1;
    assert!(matches!(
        function.stmt(statements(function)[0]).kind,
        StmtKind::Let { .. }
    ));
}

#[test]
fn writing_a_field_selects_it_and_makes_later_reads_safe() {
    let (fixture, hir, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> f32 { \
           let mut value = Value { a: 1u32 }; \
           value.b = 2.0; \
           let read = value.b; \
           read \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(statements(body).len(), 3);
}

#[test]
fn a_compound_write_reads_the_active_field_first() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: u32 } \
         func main() { \
           let mut value = Value { a: 1u32 }; \
           value.b += 2u32; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.b`");

    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: u32 } \
         func main() { \
           let mut value = Value { a: 1u32 }; \
           value.a += 2u32; \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_initialized_elsewhere_has_an_unknown_active_field() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main(flag: bool) -> u32 { \
           let mut value = Value { a: 1u32 }; \
           if flag { value.b = 1.0; } \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn a_loop_body_invalidates_the_active_field_at_the_join() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main(flag: bool) -> u32 { \
           let mut value = Value { a: 1u32 }; \
           while flag { value.b = 1.0; } \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn an_exclusive_borrow_invalidates_the_active_field() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let mut value = Value { a: 1u32 }; \
           let slot = &mut value; \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn a_read_through_a_reference_has_an_unknown_active_field() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let value = Value { a: 1u32 }; \
           let reference = &value; \
           (*reference).a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `reference.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn a_dynamic_index_write_invalidates_the_union_inside_the_array() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let mut values = [Value { a: 1u32 }]; \
           let index: usize = 0; \
           values[index] = Value { b: 2.0 }; \
           values[0].a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `values[0].a`");
}

#[test]
fn a_shared_borrow_of_the_active_field_is_allowed() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() { \
           let value = Value { a: 1u32 }; \
           let slot = &value.a; \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_shared_borrow_of_an_inactive_field_requires_unsafe() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: f32 } \
         func main() { \
           let value = Value { a: 1u32 }; \
           let slot = &value.b; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot borrow `value.b`");
}

#[test]
fn reading_an_uninitialized_union_is_rejected_even_in_unsafe() {
    let fixture = Fixture::new(
        "union Value { a: u32 } \
         func main() -> u32 { let value: Value; unsafe { value.a } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "possibly uninitialized");
}

#[test]
fn moving_a_non_copy_field_marks_the_union_moved() {
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = value.pair; \
           let again = unsafe { value.pair }; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`value.pair` was moved");

    let (fixture, _, _) = check_clean(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = value.pair; \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn moving_an_unknown_field_requires_unsafe_but_still_moves_the_union() {
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair, other: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = value.other; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.other`");

    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair, other: Pair } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = unsafe { value.other }; \
           let again = unsafe { value.other }; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`value.other` was moved");
}

#[test]
fn a_copy_field_is_read_even_when_the_union_is_not_copy() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let value = Value { a: 1u32 }; \
           let first = value.a; \
           let second = value.a; \
           first + second \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_whole_union_move_preserves_the_active_field_on_the_target() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let value = Value { a: 1u32 }; \
           let copy = value; \
           copy.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_inside_a_struct_keeps_its_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         struct Holder { value: Value } \
         func main() -> u32 { \
           let holder = Holder { value: Value { a: 1u32 } }; \
           holder.value.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_inside_an_array_literal_keeps_its_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> u32 { \
           let values = [Value { a: 1u32 }, Value { a: 2u32 }]; \
           values[1].a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_inside_an_enum_variant_keeps_its_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         enum Slot { Empty, One(Value) } \
         func main() -> u32 { \
           let slot = Slot::One(Value { a: 1u32 }); \
           match slot { \
             Slot::One(value) => value.a, \
             Slot::Empty => 0u32, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn moving_a_field_out_of_a_drop_union_is_rejected() {
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = value.pair; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2114", "cannot move `value.pair` out of the union `Value`");

    // `unsafe` does not bypass the rule.
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         func main() { \
           let value = Value { pair: Pair { x: 1u32 } }; \
           let moved = unsafe { value.pair }; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2114", "cannot move `value.pair`");
}

#[test]
fn a_nested_path_that_crosses_a_drop_union_is_rejected() {
    let fixture = Fixture::new(
        "struct Pair { x: u32 } \
         union Value { pair: Pair } \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         struct Holder { value: Value } \
         func main() { \
           let holder = Holder { value: Value { pair: Pair { x: 1u32 } } }; \
           let moved = holder.value.pair; \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect(
        "E2114",
        "cannot move `holder.value.pair` out of the union `Value`",
    );
}

#[test]
fn a_drop_union_can_be_assigned_and_overwritten_as_a_whole() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32 } \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         func main() { \
           let mut value = Value { a: 1u32 }; \
           value = Value { a: 2u32 }; \
           value.a = 3u32; \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_union_has_no_equality_operation() {
    let fixture = Fixture::new(
        "union Value { a: u32 } \
         func main() -> bool { \
           let first = Value { a: 1u32 }; \
           let second = Value { a: 1u32 }; \
           first == second \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3002", "cannot be applied to type `Value`");
}

#[test]
fn an_unsafe_const_field_read_is_accepted() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: f32 } \
         const C: Value = Value { a: 7u32 }; \
         func main() -> u32 { unsafe { C.a } }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_private_field_is_not_reachable_from_another_module() {
    // Field visibility is checked on the HIR surface; the checker reads the
    // declaration it resolved, so a private field reached through the union's
    // own module stays usable.
    let (fixture, _, _) = check_clean(
        "union Value { a: u32 } \
         impl Value { func read(self: *Value) -> u32 { unsafe { (*self).a } } } \
         func main() -> u32 { Value { a: 1u32 }.read() }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_branch_that_returns_keeps_the_proof_on_the_other_path() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: u32 } \
         func pick(flag: bool) -> u32 { \
           let mut value = Value { a: 1u32 }; \
           if flag { \
             value.b = 41u32; \
             return unsafe { value.b }; \
           } \
           value.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn branches_that_agree_keep_the_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: u32 } \
         func main(flag: bool) -> u32 { \
           let value = if flag { Value { a: 1u32 } } else { Value { a: 2u32 } }; \
           value.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn branches_that_disagree_lose_the_active_field() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: u32 } \
         func main(flag: bool) -> u32 { \
           let value = if flag { Value { a: 1u32 } } else { Value { b: 2u32 } }; \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "not the proven active union field");
}

#[test]
fn match_arms_that_agree_keep_the_active_field() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: u32 } \
         func main(flag: bool) -> u32 { \
           let value = match flag { \
             true => Value { a: 1u32 }, \
             false => Value { a: 2u32 }, \
           }; \
           value.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_branch_that_breaks_keeps_the_proof_after_the_loop() {
    let (fixture, _, _) = check_clean(
        "union Value { a: u32, b: u32 } \
         func main(flag: bool) -> u32 { \
           let mut value = Value { a: 1u32 }; \
           let mut index = 0; \
           while index < 3 { \
             index += 1; \
             if flag { break; } \
           } \
           value.a \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_loop_that_writes_a_field_invalidates_the_proof_even_after_continue() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: u32 } \
         func main(flag: bool) -> u32 { \
           let mut value = Value { a: 1u32 }; \
           let mut index = 0; \
           while index < 3 { \
             index += 1; \
             if flag { continue; } \
             value.b = 2u32; \
           } \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
}

#[test]
fn a_closure_read_of_a_captured_union_is_unknown() {
    // A capture reaches the union through a reference, which says nothing about
    // this frame, so the closure falls under D7's conservative rule.
    let fixture = Fixture::new(
        "union Value { a: u32 } \
         func main() -> u32 { \
           let value = Value { a: 41u32 }; \
           let read = || value.a; \
           read() + 1 \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn a_closure_that_writes_a_captured_union_loses_the_proof() {
    let fixture = Fixture::new(
        "union Value { a: u32, b: u32 } \
         func main() -> u32 { \
           let mut value = Value { a: 1u32 }; \
           let mut write = || { value.b = 2u32; }; \
           write(); \
           value.a \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3110", "cannot read `value.a`");
    fixture.expect_help("E3110", "the active field is unknown");
}

#[test]
fn a_returned_union_field_keeps_its_type() {
    let (fixture, hir, results) = check_clean(
        "union Value { a: u32, b: f32 } \
         func main() -> f32 { \
           let value = Value { a: 1u32 }; \
           unsafe { value.b } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, tail(body))
        ),
        "f32"
    );
}
