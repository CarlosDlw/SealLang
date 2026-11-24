//! Loan, borrow, and move conflicts inside a union.
//!
//! Every union field shares one storage region, so a loan of any field is a
//! loan of the union. Two accesses to different fields therefore conflict
//! exactly like two accesses to different fields of a struct would not.

use super::support::{check_clean, check_errors};

#[test]
fn an_exclusive_borrow_of_one_field_blocks_a_read_of_another() {
    let fixture = check_errors(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let mut value = Value { a: 1u32 };\n  let slot = &mut value.a;\n  let read = unsafe { value.b };\n  *slot + read\n}\n",
    );
    fixture.expect("E5007", "because `value.a` is exclusively borrowed");
}

#[test]
fn a_shared_borrow_blocks_a_write_of_another_field() {
    let fixture = check_errors(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let mut value = Value { a: 1u32 };\n  let slot = &value.a;\n  value.b = 2u32;\n  *slot\n}\n",
    );
    fixture.expect("E5001", "borrowed");
}

#[test]
fn a_shared_borrow_blocks_a_move_of_another_field() {
    let fixture = check_errors(
        "struct Pair { x: u32 }\n\
         union Value { pair: Pair, other: u32 }\n\
         func f() -> u32 {\n  let value = Value { pair: Pair { x: 1u32 } };\n  let slot = &value.pair;\n  let moved = value.pair;\n  (*slot).x + moved.x\n}\n",
    );
    fixture.expect(
        "E5002",
        "cannot move out of `value.pair` because it is borrowed",
    );
}

#[test]
fn borrowing_through_an_inactive_field_is_the_same_loan() {
    let fixture = check_errors(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let mut value = Value { a: 1u32 };\n  let slot = unsafe { &value.b };\n  value.a = 2u32;\n  *slot + unsafe { value.a }\n}\n",
    );
    fixture.expect("E5001", "borrowed");
}

#[test]
fn two_disjoint_unions_do_not_conflict() {
    check_clean(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let mut first = Value { a: 1u32 };\n  let mut second = Value { b: 2u32 };\n  let left = &mut first.a;\n  let right = &mut second.b;\n  *left = 3u32;\n  *right = 4u32;\n  let first_read = unsafe { first.a };\n  let second_read = unsafe { second.b };\n  first_read + second_read\n}\n",
    );
}

#[test]
fn a_nested_union_sibling_conflicts_with_the_outer_field() {
    let fixture = check_errors(
        "union Inner { a: u32 }\n\
         union Outer { inner: Inner, tag: u32 }\n\
         func f() -> u32 {\n  let mut outer = Outer { inner: Inner { a: 1u32 } };\n  let slot = &mut outer.inner.a;\n  let tag = unsafe { outer.tag };\n  *slot + tag\n}\n",
    );
    fixture.expect("E5007", "because `outer.inner.a` is exclusively borrowed");
}

#[test]
fn a_nested_union_field_and_its_outer_sibling_share_one_loan() {
    let fixture = check_errors(
        "union Inner { a: u32 }\n\
         union Outer { inner: Inner, tag: u32 }\n\
         func f() -> u32 {\n  let mut outer = Outer { inner: Inner { a: 1u32 } };\n  let slot = &outer.inner.a;\n  outer.tag = 2u32;\n  *slot\n}\n",
    );
    fixture.expect("E5001", "borrowed");
}

#[test]
fn a_union_inside_a_struct_loans_the_struct_path() {
    let fixture = check_errors(
        "union Value { a: u32, b: u32 }\n\
         struct Holder { value: Value, tag: u32 }\n\
         func f() -> u32 {\n  let mut holder = Holder { value: Value { a: 1u32 }, tag: 2u32 };\n  let slot = &holder.value.a;\n  holder.value.b = 3u32;\n  *slot\n}\n",
    );
    fixture.expect("E5001", "borrowed");
}

#[test]
fn two_shared_borrows_of_the_same_active_field_are_allowed() {
    check_clean(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let value = Value { a: 1u32 };\n  let first = &value.a;\n  let second = &value.a;\n  *first + *second\n}\n",
    );
}

#[test]
fn a_union_read_after_the_borrow_ends_is_allowed() {
    check_clean(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let mut value = Value { a: 1u32 };\n  let slot = &mut value.a;\n  *slot = 2u32;\n  unsafe { value.a }\n}\n",
    );
}

#[test]
fn moving_the_whole_union_while_a_field_is_borrowed_is_rejected() {
    let fixture = check_errors(
        "union Value { a: u32, b: u32 }\n\
         func f() -> u32 {\n  let value = Value { a: 1u32 };\n  let slot = &value.a;\n  let moved = value;\n  *slot + unsafe { moved.a }\n}\n",
    );
    fixture.expect("E5002", "cannot move out of `value` because it is borrowed");
}
