//! Ownership and borrow checking of `match`.

use super::support::{Fixture, check_clean, check_errors};

fn check_with_destructors(names: &[&str], source: &str) -> Fixture {
    let fixture = Fixture::new(source);
    fixture.check_with_destructors(names);
    fixture
}

fn codes(fixture: &Fixture) -> Vec<String> {
    fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            diagnostic
                .code()
                .map_or_else(|| "<none>".to_owned(), |code| code.as_str().to_owned())
        })
        .collect()
}

#[test]
fn a_non_moving_match_keeps_the_scrutinee_usable() {
    check_clean(
        "enum Mode { On, Off } \
         func main() -> i32 { \
           let mode = Mode::On; \
           let first = match mode { _ => 1 }; \
           let second = match mode { _ => 0 }; \
           first + second \
         }",
    );
}

#[test]
fn a_partial_match_move_keeps_the_sibling_field_usable() {
    check_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> i32 { \
           let mut total = match pair { Pair { first, second: _ } => first.value }; \
           total += pair.second.value; \
           total \
         }",
    );
}

#[test]
fn a_non_copy_field_can_be_moved_out_of_the_scrutinee() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func read(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) => token.value, Holder::Empty => 0 } \
         } \
         func main() -> i32 { read(Holder::Full(Token { value: 42 })) }",
    );
}

#[test]
fn using_the_scrutinee_while_it_is_exclusively_borrowed_is_rejected() {
    let fixture = check_errors(
        "enum Mode { On, Off } \
         func toggle(mode: *mut Mode) { *mode = Mode::Off; } \
         func main() -> i32 { \
           let mut mode = Mode::On; \
           let reference = &mut mode; \
           let value = match mode { Mode::On => 1, Mode::Off => 0 }; \
           toggle(reference); \
           value \
         }",
    );
    let codes = codes(&fixture);
    assert!(
        codes.iter().any(|code| code == "E5007" || code == "E5002"),
        "expected a use while borrowed, got {codes:?}"
    );
}

#[test]
fn a_shared_reference_binding_can_outlive_the_match() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func read(holder: *Holder) -> i32 { \
           if let Holder::Full(token) = holder { \
             (*token).value \
           } else { \
             0 \
           } \
         }",
    );
}

#[test]
fn a_guard_may_read_a_reference_binding() {
    check_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func read(holder: *Holder) -> i32 { \
           match holder { \
             Holder { token } if (*token).value > 0 => (*token).value, \
             _ => 0, \
           } \
         }",
    );
}

#[test]
fn an_exclusive_reference_binding_blocks_exclusive_use_of_the_scrutinee() {
    let fixture = check_errors(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func reset(holder: *mut Holder) { (*holder).token = Token { value: 0 }; } \
         func read(holder: *mut Holder) -> i32 { \
           let token = match holder { Holder { token } => token }; \
           reset(holder); \
           (*token).value \
         }",
    );
    let codes = codes(&fixture);
    assert!(
        codes
            .iter()
            .any(|code| code == "E5007" || code == "E5002" || code == "E5009"),
        "expected a use while borrowed, got {codes:?}"
    );
}

#[test]
fn a_reference_binding_does_not_drop_the_payload() {
    let fixture = check_with_destructors(
        &["Token"],
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func read(holder: *Holder) -> i32 { \
           match holder { Holder { token } => (*token).value } \
         }",
    );
    fixture.assert_clean();
}

#[test]
fn a_match_arm_may_borrow_the_value_it_bound() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func read(token: *Token) -> i32 { (*token).value } \
         func classify(holder: Holder) -> i32 { \
           match holder { Holder::Full(token) => read(&token), Holder::Empty => 0 } \
         } \
         func main() -> i32 { classify(Holder::Full(Token { value: 42 })) }",
    );
}
