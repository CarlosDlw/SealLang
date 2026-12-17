//! Borrow checking `if let` expressions.

use super::support::check_clean;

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
fn a_partial_if_let_move_keeps_a_sibling_field_usable() {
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
}

#[test]
fn an_unqualified_variant_pattern_moves_its_payload_like_the_qualified_form() {
    check_clean(
        "use root::Option::Some; \
         struct Payload { value: i32 } \
         enum Option { None, Some(Payload) } \
         func main(option: Option) -> i32 { \
           if let Some(payload) = option { payload.value } else { 0 } \
         }",
    );
}

#[test]
fn a_copy_field_can_be_bound_through_a_shared_reference() {
    let _ = check_clean(
        "enum Option { None, Some(i32) } \
         func read(option: *Option) -> i32 { \
           if let Option::Some(inner) = option { inner } else { 0 } \
         }",
    );
}
