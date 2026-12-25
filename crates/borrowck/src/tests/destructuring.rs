//! Ownership and borrow checking of destructuring, `let ... else`, and
//! parameter patterns.

use super::support::{Fixture, check_clean, check_errors};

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
fn a_partial_let_move_keeps_a_sibling_field_usable() {
    check_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> i32 { \
           let Pair { first, second: _ } = pair; \
           first.value + pair.second.value \
         }",
    );
}

#[test]
fn moving_the_place_in_a_let_else_loop_is_rejected_on_the_next_iteration() {
    let fixture = check_errors(
        "struct Token { value: i32 } \
         enum Option { None, Some(Token) } \
         func main(option: Option) -> i32 { \
           let mut total = 0; \
           while true { \
             let Option::Some(token) = option else { break; }; \
             total += token.value; \
           } \
           total \
         }",
    );
    let codes = codes(&fixture);
    assert!(
        codes
            .iter()
            .any(|code| code == "E5005" || code == "E5001" || code == "E5002"),
        "expected a moved or borrowed rejection, got {codes:?}"
    );
}

#[test]
fn a_wildcard_let_leaves_a_non_copy_place_usable() {
    check_clean(
        "struct Token { value: i32 } \
         func main(token: Token) -> i32 { \
           let _ = token; \
           token.value \
         }",
    );
}

#[test]
fn a_wildcard_let_drops_an_owned_value_without_a_binding() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         func main() { let _ = Token { value: 1 }; }",
    );
    fixture.check_with_destructors(&["Token"]);
    fixture.assert_clean();
}

#[test]
fn a_let_else_failure_keeps_the_place_subject_intact_for_else() {
    check_clean(
        "struct Token { value: i32 } \
         enum Option { None, Some(Token) } \
         func main(option: Option) -> i32 { \
           let Option::Some(token) = option else { \
             return match option { Option::None => 0, Option::Some(_) => 1 }; \
           }; \
           token.value \
         }",
    );
}

#[test]
fn a_reference_binding_borrows_the_matched_place() {
    check_clean(
        "struct Payload { value: i32 } \
         func read(payload: *Payload) -> i32 { \
           let Payload { ref value } = payload; \
           *value \
         } \
         func bump(payload: *mut Payload) -> i32 { \
           let Payload { ref mut value } = payload; \
           *value = *value + 1; \
           *value \
         }",
    );
}

#[test]
fn an_exclusive_reference_binding_blocks_use_of_the_subject() {
    let fixture = check_errors(
        "struct Payload { value: i32 } \
         func main() -> i32 { \
           let mut payload = Payload { value: 1 }; \
           let Payload { ref mut value } = payload; \
           let read = payload.value; \
           *value = *value + read; \
           *value \
         }",
    );
    let codes = codes(&fixture);
    assert!(
        codes
            .iter()
            .any(|code| code == "E5001" || code == "E5002" || code == "E5007" || code == "E5008"),
        "expected a conflicting borrow, got {codes:?}"
    );
}

#[test]
fn a_temporary_subject_borrowed_by_a_binding_lives_for_the_block() {
    check_clean(
        "struct Payload { value: i32 } \
         func main() -> i32 { \
           let Payload { ref value } = Payload { value: 1 }; \
           *value \
         }",
    );
}

#[test]
fn a_reference_binding_cannot_escape_its_temporary_subject() {
    let fixture = check_errors(
        "struct Payload { value: i32 } \
         func main() -> *i32 { \
           let Payload { ref value } = Payload { value: 1 }; \
           value \
         }",
    );
    let codes = codes(&fixture);
    assert!(
        codes.iter().any(|code| code == "E5004"),
        "expected a local-lifetime rejection, got {codes:?}"
    );
}

#[test]
fn a_let_else_in_a_loop_handles_each_fresh_subject() {
    check_clean(
        "struct Token { value: i32 } \
         enum Option { None, Some(Token) } \
         func make(flag: bool) -> Option { \
           if flag { Option::Some(Token { value: 1 }) } else { Option::None } \
         } \
         func main() -> i32 { \
           let mut total = 0; \
           while true { \
             let Option::Some(token) = make(true) else { break; }; \
             let read = token.value; \
             if read > 5 { return total; } \
             total += read; \
           } \
           total \
         }",
    );
}

#[test]
fn a_parameter_pattern_binds_and_drops_each_field_once() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         func consume(Token { value }: Token) -> i32 { value } \
         func main() -> i32 { consume(Token { value: 1 }) }",
    );
    fixture.check_with_destructors(&["Token"]);
    fixture.assert_clean();
}
