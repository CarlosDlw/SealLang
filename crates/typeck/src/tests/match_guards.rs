//! Type checking of `match` guards over pattern bindings.

use super::support::{check_clean, check_errors};

#[test]
fn a_guard_may_read_a_non_copy_field() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func read(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if token.value > 0 => 1, _ => 0 } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_guard_may_call_a_shared_method_on_a_non_copy_binding() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         impl Token { func read(self: *Token) -> i32 { (*self).value } } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if token.read() > 0 => 1, _ => 0 } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_guard_may_read_a_binding_before_the_arm_moves_it() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func consume(token: Token) -> i32 { token.value } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if token.value > 0 => consume(token), \
             _ => 0, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_guard_cannot_move_a_non_copy_binding() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func takes(token: Token) -> bool { token.value > 0 } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if takes(token) => 1, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot move");
    fixture.expect_help("E2045", "move the check into the arm body");
}

#[test]
fn a_guard_cannot_consume_a_non_copy_binding_by_method_receiver() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         impl Token { func consume(self: Token) -> bool { self.value > 0 } } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if token.consume() => 1, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot consume");
    fixture.expect_help("E2045", "move the check into the arm body");
}

#[test]
fn a_guard_cannot_write_to_a_binding_field() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if { token.value = 1; true } => 1, \
             _ => 0, \
           } \
         }",
    );
    fixture.expect("E2045", "cannot write");
    fixture.expect_help("E2045", "move the mutation into the arm body");
}

#[test]
fn a_guard_cannot_borrow_a_binding_exclusively() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func mutate(token: *mut Token) -> bool { (*token).value = 1; true } \
         func check(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) if mutate(&mut token) => 1, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot borrow");
    fixture.expect_help("E2045", "move the mutation into the arm body");
}

#[test]
fn a_guard_cannot_move_a_binding_into_an_aggregate() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         struct Pair { token: Token } \
         enum Holder { Empty, Full(Token) } \
         func accepts(pair: Pair) -> bool { pair.token.value > 0 } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if accepts(Pair { token: token }) => 1, \
             _ => 0, \
           } \
         }",
    );
    fixture.expect("E2045", "cannot move");
}

#[test]
fn a_guard_may_call_a_closure_that_borrows_a_binding() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if (|| token.value > 0)() => 1, \
             _ => 0, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_guard_cannot_call_a_closure_that_consumes_a_binding() {
    let (fixture, _, _) = check_errors(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func consume(token: Token) -> bool { token.value > 0 } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if (move || consume(token))() => 1, \
             _ => 0, \
           } \
         }",
    );
    fixture.expect("E2045", "cannot consume");
}

#[test]
fn a_guard_accepts_overlapping_or_pattern_bindings() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token), Other(Token) } \
         func check(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) | Holder::Other(token) if token.value > 0 => 1, \
             _ => 0, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn an_or_pattern_guard_must_have_type_bool() {
    let (fixture, _, _) = check_errors(
        r#"
struct Token { value: i32 }
enum Holder { Empty, Full(Token), Other(Token) }
func check(holder: Holder) -> i32 {
  match holder {
    Holder::Full(token) | Holder::Other(token) if token.value => 1,
    _ => 0,
  }
}
"#,
    );
    fixture.expect("E3003", "expected `bool`");
}

#[test]
fn a_guard_reading_an_inactive_union_field_requires_unsafe() {
    let (fixture, _, _) = check_errors(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           match value { Value { integer } if value.float > 0.0 => 1u32, _ => 0u32 } \
         }",
    );
    fixture.expect("E3110", "not the proven active union field");
}

#[test]
fn a_failed_union_guard_keeps_the_active_field_for_the_next_arm() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func pick() -> u32 { \
           let value = Value { integer: 10u32 }; \
           match value { \
             Value { integer } if integer > 5u32 => integer, \
             Value { integer } => integer, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}
