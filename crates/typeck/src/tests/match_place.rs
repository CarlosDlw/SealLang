//! Type-checking flow for place-based match ownership and partial moves.

use super::support::{Fixture, check_clean};

#[test]
fn a_wildcard_match_keeps_a_non_copy_local_usable() {
    let (fixture, _, _) = check_clean(
        "struct Token { value: i32 } \
         func main() -> i32 { \
           let token = Token { value: 1 }; \
           let first = match token { _ => 1 }; \
           let second = match token { _ => 2 }; \
           token.value + first + second \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn a_partial_match_move_keeps_a_sibling_field_usable_and_rejects_the_moved_field() {
    check_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> i32 { \
           let moved = match pair { Pair { first, second: _ } => first.value }; \
           moved + pair.second.value \
         }",
    );

    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> i32 { \
           let moved = match pair { Pair { first, second: _ } => first.value }; \
           moved + pair.first.value \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`pair.first` was moved");
}

#[test]
fn a_partial_match_move_rejects_moving_the_whole_value() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> Pair { \
           let moved = match pair { Pair { first, second: _ } => first.value }; \
           let _ = moved; \
           pair \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`pair` is possibly uninitialized");
}

#[test]
fn a_match_arm_body_sees_the_moved_source_path() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pair: Pair) -> i32 { \
           match pair { Pair { first, second: _ } => { first.value } } \
           pair.first.value \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`pair.first` was moved");
}

#[test]
fn a_match_merges_partial_moves_across_arms() {
    check_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         enum Mode { Take, Skip } \
         func main(pair: Pair, mode: Mode) -> i32 { \
           let total = match mode { \
             Mode::Take => match pair { Pair { first, second: _ } => first.value }, \
             Mode::Skip => 0, \
           }; \
           total + pair.second.value \
         }",
    );
}

#[test]
fn a_guard_reads_the_scrutinee_before_the_pattern_move() {
    let (fixture, _, _) = check_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> u32 { \
           let value = Value { integer: 1u32 }; \
           match value { \
             Value { integer } if value.integer > 0u32 => integer, \
             _ => 0u32, \
           } \
         }",
    );
    assert!(fixture.diagnostics().is_empty());
}

#[test]
fn an_if_let_failure_branch_keeps_the_scrutinee_usable() {
    check_clean(
        "struct Payload { value: i32 } \
         enum Option { None, Some(Payload) } \
         func main(option: Option) -> i32 { \
           if let Option::Some(payload) = option { \
             payload.value \
           } else { \
             match option { Option::None => 0, Option::Some(_) => 1 } \
           } \
         }",
    );
}

#[test]
fn a_successful_if_let_move_rejects_using_the_moved_path() {
    for pattern in ["Option::Some(payload)", "Some(payload)"] {
        let source = format!(
            "use root::Option::Some; \
             struct Payload {{ value: i32 }} \
             enum Option {{ None, Some(Payload) }} \
             func consume(option: Option) -> i32 {{ 0 }} \
             func main(option: Option) -> i32 {{ \
               if let {pattern} = option {{ let copied = payload.value; }} \
               consume(option) \
             }}"
        );
        let fixture = Fixture::new(&source);
        let _ = fixture.check(64);
        fixture.expect("E3011", "`option` is possibly uninitialized");
    }
}

#[test]
fn a_partial_if_let_move_keeps_a_sibling_field_usable_and_rejects_the_moved_field() {
    check_clean(
        "struct Payload { value: i32 } \
         enum Option { None, Some(Payload) } \
         struct Wrapper { option: Option, extra: i32 } \
         func main(wrapper: Wrapper) -> i32 { \
           let mut total = wrapper.extra; \
           if let Wrapper { option: Option::Some(payload), extra: _ } = wrapper { \
             total += payload.value; \
           } \
           total + wrapper.extra \
         }",
    );

    let fixture = Fixture::new(
        "struct Payload { value: i32 } \
         enum Option { None, Some(Payload) } \
         struct Wrapper { option: Option, extra: i32 } \
         func main(wrapper: Wrapper) -> i32 { \
           if let Wrapper { option: Option::Some(payload), extra: _ } = wrapper { \
             let _ = payload.value; \
           } \
           match wrapper.option { Option::None => 0, Option::Some(payload) => payload.value } \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`wrapper.option` is possibly uninitialized");
}

#[test]
fn an_array_pattern_move_tracks_the_element_index() {
    check_clean(
        "struct Token { value: i32 } \
         func main() -> i32 { \
           let values = [Token { value: 1 }, Token { value: 2 }]; \
           let first = match values { [first, _] => first.value }; \
           first + values[1].value \
         }",
    );

    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         func main() -> i32 { \
           let values = [Token { value: 1 }, Token { value: 2 }]; \
           let first = match values { [first, _] => first.value }; \
           let copy = values; \
           first + copy[1].value \
         }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`values` is possibly uninitialized");
}
