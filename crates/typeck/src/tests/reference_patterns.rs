//! Struct and variant patterns that match through references.

use super::support::{
    Fixture, check_clean, check_errors, first_binding, function, match_arms, ty_text_with,
};

#[test]
fn a_struct_pattern_matches_through_a_reference() {
    let (_, _, _) = check_clean(
        "struct Point { x: i32, y: i32 } \
         func total(point: *Point) -> i32 { match point { Point { x, y } => x + y } }",
    );
    let (_, _, _) = check_clean(
        "struct Point { x: i32, y: i32 } \
         func total(point: *mut Point) -> i32 { match point { Point { x, y } => x + y } }",
    );
    let (_, _, _) = check_clean(
        "struct Point { x: i32 } \
         func total(point: **Point) -> i32 { match point { Point { x } => x } }",
    );
}

#[test]
fn a_variant_pattern_matches_through_a_reference() {
    let (_, _, _) = check_clean(
        "enum Mode { On, Off } \
         func value(mode: *Mode) -> i32 { match mode { Mode::On => 1, Mode::Off => 0 } }",
    );
    let (_, _, _) = check_clean(
        "enum Pair { Both(i32, i32), Neither } \
         func value(pair: *Pair) -> i32 { \
           match pair { Pair::Both(left, right) => left + right, Pair::Neither => 0 } \
         }",
    );
}

#[test]
fn a_nested_reference_field_is_dereferenced_by_its_pattern() {
    let (_, _, _) = check_clean(
        "struct Inner { value: i32 } \
         struct Outer { inner: *Inner } \
         func read(outer: *Outer) -> i32 { \
           match outer { Outer { inner: Inner { value } } => value } \
         }",
    );
}

#[test]
fn a_non_copy_field_binds_by_reference() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func read(holder: *Holder) -> i32 { \
           match holder { Holder { token } => (*token).value } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the field binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );
}

#[test]
fn an_exclusive_non_copy_field_binds_exclusively() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func write(holder: *mut Holder) -> i32 { \
           match holder { \
             Holder { token } => { \
               (*token).value = 9; \
               (*token).value \
             } \
           } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "write");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the field binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*mut Token"
    );
}

#[test]
fn a_shared_layer_makes_a_nested_reference_shared() {
    for (source, expected) in [
        (
            "func read(holder: **Holder) -> i32 { match holder { Holder { token } => (*token).value } }",
            "*Token",
        ),
        (
            "func read(holder: *mut *Holder) -> i32 { match holder { Holder { token } => (*token).value } }",
            "*Token",
        ),
    ] {
        let source =
            format!("struct Token {{ value: i32 }} struct Holder {{ token: Token }} {source}");
        let (fixture, hir, results) = check_clean(&source);
        let (_, body) = function(&fixture, &hir, "read");
        let arms = match_arms(body);
        let binding = first_binding(body, arms[0].pattern).expect("the field binds");
        assert_eq!(
            ty_text_with(
                &fixture,
                &hir,
                results.local_ty(binding).expect("binding type")
            ),
            expected
        );
    }
}

#[test]
fn an_at_pattern_keeps_the_reference_binding() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func read(holder: *Holder) -> i32 { \
           match holder { \
             Holder { token: whole @ Token { value } } => (*whole).value + value, \
           } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the field binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );
}

#[test]
fn an_or_pattern_keeps_the_reference_binding() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         enum Maybe { Empty, First(Token), Second(Token) } \
         func read(value: *Maybe) -> i32 { \
           match value { \
             Maybe::First(token) | Maybe::Second(token) => (*token).value, \
             Maybe::Empty => 0, \
           } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the payload binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );
}

#[test]
fn an_array_element_through_a_reference_binds_by_reference() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         func first(values: *[Token; 2]) -> i32 { \
           match values { [token, _] => (*token).value } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "first");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the element binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );
}

#[test]
fn a_copy_field_keeps_its_by_value_binding() {
    let (fixture, hir, results) = check_clean(
        "struct Point { x: i32 } \
         func read(point: *Point) -> i32 { match point { Point { x } => x } }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let arms = match_arms(body);
    let binding = first_binding(body, arms[0].pattern).expect("the field binds");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "i32"
    );
}

#[test]
fn a_shared_reference_reads_copy_fields() {
    let (_, _, _) = check_clean(
        "struct Token { value: i32, flag: bool } \
         func read(token: *Token) -> i32 { \
           match token { Token { value, flag: true } => value, Token { value: _, flag: _ } => 0 } \
         }",
    );
}

#[test]
fn a_literal_pattern_dereferences_the_reference_value() {
    let (_, _, _) = check_clean("func f(value: *i32) -> i32 { match value { 0 => 0, _ => 1 } }");
    let (_, _, _) =
        check_clean("func f(value: **i32) -> i32 { match value { 0 => 0, 1..=9 => 1, _ => 2 } }");
    let (_, _, _) =
        check_clean("func f(value: **bool) -> i32 { match value { true => 1, false => 0 } }");
}

#[test]
fn a_reference_pattern_peels_exactly_one_layer() {
    let (fixture, hir, results) =
        check_clean("func f(value: *i32) -> i32 { match value { &x => x } }");
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "i32"
    );

    let (fixture, hir, results) =
        check_clean("func f(value: *i32) -> i32 { match value { x => *x } }");
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*i32"
    );

    check_clean(
        "struct Token { value: i32 } \
         func f(token: *Token) -> i32 { match token { &Token { value } => value } }",
    );
    check_clean(
        "struct Token { value: i32 } \
         func f(token: *mut Token) -> i32 { match token { &mut Token { value } => value } }",
    );
}

#[test]
fn a_shared_reference_pattern_binds_non_copy_payloads_shared() {
    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         func f(token: *Token) -> i32 { \
           match token { &whole @ Token { value: _ } => (*whole).value } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*Token"
    );

    let (fixture, hir, results) = check_clean(
        "struct Token { value: i32 } \
         func f(token: *mut Token) -> i32 { \
           match token { &mut whole @ Token { value: _ } => (*whole).value } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "f");
    let binding = first_binding(body, match_arms(body)[0].pattern).expect("the binding exists");
    assert_eq!(
        ty_text_with(
            &fixture,
            &hir,
            results.local_ty(binding).expect("binding type")
        ),
        "*mut Token"
    );
}

#[test]
fn reference_patterns_reject_non_references_and_shared_exclusive_layers() {
    let (fixture, _, _) = check_errors("func f(value: i32) -> i32 { match value { &x => x } }");
    fixture.expect("E2126", "needs a reference");
    fixture.expect_help("E2126", "remove the `&`");

    let (fixture, _, _) = check_errors("func f(value: i32) -> i32 { match value { &mut x => x } }");
    fixture.expect("E2126", "needs a reference");

    let (fixture, _, _) =
        check_errors("func f(value: *i32) -> i32 { match value { &mut x => x } }");
    fixture.expect("E2127", "needs an exclusive reference");

    let (fixture, _, _) =
        check_errors("func f(value: *mut *mut i32) -> i32 { match value { & &mut x => x } }");
    fixture.expect("E2127", "cannot match through a shared reference");

    check_clean("func f(value: *mut i32) -> i32 { match value { &x => x } }");
    check_clean("func f(value: *mut i32) -> i32 { match value { &mut x => x } }");
    check_clean("func f(value: *mut *mut i32) -> i32 { match value { &mut &mut x => x } }");
}

#[test]
fn literals_and_ranges_auto_dereference_after_an_explicit_reference_pattern() {
    check_clean("func f(value: **i32) -> i32 { match value { &0 => 1, &1..=9 => 2, _ => 0 } }");
    check_clean(
        "func f(value: *i32) -> i32 { match value { &(1 | 2) => 1, &3 | &4 => 2, _ => 0 } }",
    );
    check_clean(
        "struct Point { x: *i32 } \
         func f(point: Point) -> i32 { match point { Point { x: 0 } => 1, _ => 0 } }",
    );
}

#[test]
fn or_pattern_alternatives_must_agree_on_reference_binding_modes() {
    check_clean("func f(value: i32) -> i32 { match value { ref x | ref x => *x } }");

    let (fixture, _, _) =
        check_errors("func f(value: i32) -> i32 { match value { ref x | x => 0 } }");
    fixture.expect("E2041", "types or binding modes");

    let (fixture, _, _) =
        check_errors("func f(value: i32) -> i32 { match value { mut x | x => { x = 1; x } } }");
    fixture.expect("E2041", "different modifiers");

    let (fixture, _, _) = check_errors(
        "struct Point { x: i32 } \
         func f(value: *mut Point) -> i32 { \
           match value { Point { ref x } | Point { x } => x } \
         }",
    );
    fixture.expect("E2041", "types or binding modes");
}

#[test]
fn guard_rules_apply_to_reference_pattern_bindings() {
    check_clean(
        "func f(value: *mut i32) -> i32 { \
           match value { &mut x if x > 0 => x, _ => 0 } \
         }",
    );
    check_clean(
        "func f(value: *mut i32) -> i32 { \
           match value { &mut ref mut x if *x > 0 => *x, _ => 0 } \
         }",
    );
    check_clean(
        "func f(value: *mut i32) -> i32 { \
           match value { \
             &mut ref mut x if { let alias = x; true } => *x, \
             _ => 0, \
           } \
         }",
    );

    let (fixture, _, _) = check_errors(
        "func f(value: *mut i32) -> i32 { \
           match value { &mut ref mut x if { *x = 1; true } => *x, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot write");

    let (fixture, _, _) = check_errors(
        "func takes(pointer: *mut i32) -> bool { (*pointer) > 0 } \
         func f(value: *mut i32) -> i32 { \
           match value { &mut ref mut x if takes(&mut *x) => *x, _ => 0 } \
         }",
    );
    fixture.expect("E2045", "cannot borrow");
}

#[test]
fn coverage_through_a_reference_reports_the_missing_variant() {
    let fixture = Fixture::new(
        "enum Mode { On, Off } func f(mode: *Mode) -> i32 { match mode { Mode::On => 1 } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3032", "Mode::Off");

    let fixture = Fixture::new(
        "enum Mode { On, Off } func f(mode: *Mode) -> i32 { match mode { _ => 0, Mode::On => 1 } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3033", "unreachable");
}

#[test]
fn a_recursive_enum_by_reference_does_not_expand_forever() {
    let (_, _, _) = check_clean(
        "enum List { Empty, Node(i32, *List) } \
         func sum(list: *List) -> i32 { \
           match list { List::Node(value, next) => value + sum(next), List::Empty => 0 } \
         }",
    );
    let (_, _, _) = check_clean(
        "enum List<T> { Empty, Node(T, *List<T>) } \
         func sum(list: *List<i32>) -> i32 { \
           match list { List::Node(value, next) => value + sum(next), List::Empty => 0 } \
         }",
    );
}
