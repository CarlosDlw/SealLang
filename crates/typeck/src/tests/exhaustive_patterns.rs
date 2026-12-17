//! Exhaustiveness and reachability with instantiated types and exact domains.

use super::support::{Fixture, check_clean, check_errors_with_width, check_with_width};

fn expect_error(source: &str, code: &str, fragment: &str) -> Fixture {
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    fixture.expect(code, fragment);
    fixture
}

#[test]
fn generic_enum_and_struct_fields_use_instantiated_types() {
    let (_, _, _) = check_clean(
        "enum Maybe<T> { Just(T), Nothing } \
         func main(value: Maybe<u8>) -> i32 { \
           match value { Maybe::Just(0..=255) => 1, Maybe::Nothing => 0 } \
         }",
    );
    let (_, _, _) = check_clean(
        "struct Wrapper<T> { value: T } \
         func main(value: Wrapper<u8>) -> i32 { \
           match value { Wrapper { value: 0..=255 } => 1 } \
         }",
    );
    let fixture = expect_error(
        "enum Maybe<T> { Just(T), Nothing } \
         func main(value: Maybe<u8>) -> i32 { \
           match value { Maybe::Just(0..=9) => 1, Maybe::Nothing => 0 } \
         }",
        "E3032",
        "Maybe::Just(10..=255)",
    );
    assert!(
        fixture
            .diagnostics()
            .iter()
            .all(|diagnostic| !diagnostic.message().contains("255..=")),
        "the witness must describe the exact missing range"
    );

    let _ = expect_error(
        "enum Maybe<T> { Just(T), Nothing } \
         func main(value: Maybe<u8>) -> i32 { \
           match value { Maybe::Nothing => 0 } \
         }",
        "E3032",
        "Maybe::Just(",
    );
}

#[test]
fn nested_generic_payloads_and_references_stay_concrete() {
    let (_, _, _) = check_clean(
        "enum Maybe<T> { Just(T), Nothing } \
         struct Wrap<T> { value: Maybe<T> } \
         func main(wrap: Wrap<u8>) -> i32 { \
           match wrap { \
             Wrap { value: Maybe::Just(0..=255) } => 1, \
             Wrap { value: Maybe::Nothing } => 0, \
           } \
         }",
    );
    let (_, _, _) = check_clean(
        "enum Maybe<T> { Just(T), Nothing } \
         struct Wrap<T> { value: Maybe<T> } \
         func main(wrap: *Wrap<u8>) -> i32 { \
           match wrap { \
             Wrap { value: Maybe::Just(0..=255) } => 1, \
             Wrap { value: Maybe::Nothing } => 0, \
           } \
         }",
    );
    let (_, _, _) = check_clean(
        "enum Maybe<T> { Just(T), Nothing } \
         func main(value: *Maybe<u8>) -> i32 { \
           match value { Maybe::Just(0..=255) => 1, Maybe::Nothing => 0 } \
         }",
    );
}

#[test]
fn generic_const_array_fields_use_concrete_lengths() {
    let single = "struct Buffer<const N: usize> { data: [u8; N] } \
         func main(buffer: Buffer<2>) -> i32 { \
           match buffer { Buffer { data: [0, 0] } => 1 } \
         }";
    expect_error(single, "E3032", "non-exhaustive match");

    let (_, _, _) = check_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func main(buffer: Buffer<2>) -> i32 { \
           match buffer { \
             Buffer { data: [0, 0] } => 1, \
             Buffer { data: [_, _] } => 2, \
           } \
         }",
    );
    expect_error(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func main(buffer: Buffer<2>) -> i32 { \
           match buffer { \
             Buffer { data: [_, _] } => 1, \
             Buffer { data: [0, 0] } => 2, \
           } \
         }",
        "E3033",
        "unreachable",
    );
}

#[test]
fn generic_slice_fields_use_instantiated_element_types() {
    let source = "struct Holder<T> { values: *[T] } \
         func main(holder: Holder<u8>) -> i32 { \
           match holder { \
             Holder { values: [] } => 0, \
             Holder { values: [0..=255, ..] } => 1, \
           } \
         }";
    let _ = check_clean(source);

    expect_error(
        "struct Holder<T> { values: *[T] } \
         func main(holder: Holder<u8>) -> i32 { \
           match holder { Holder { values: [] } => 0 } \
         }",
        "E3032",
        "non-exhaustive match",
    );
}

#[test]
fn generic_for_patterns_use_instantiated_types() {
    let (_, _, _) = check_clean(
        "struct Wrapper<T> { value: T } \
         func main(values: [Wrapper<u8>; 2]) -> i32 { \
           let mut total = 0; \
           for Wrapper { value } in values { total += value as i32; } \
           total \
         }",
    );
    expect_error(
        "struct Wrapper<T> { value: T } \
         func main(values: [Wrapper<u8>; 2]) -> i32 { \
           let mut total = 0; \
           for Wrapper { value: 0 } in values { total += value as i32; } \
           total \
         }",
        "E3034",
        "does not match every element",
    );
    let (_, _, _) = check_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func main(values: [Buffer<2>; 1]) -> i32 { \
           let mut total = 0; \
           for Buffer { data: [first, _] } in values { total += first as i32; } \
           total \
         }",
    );
    expect_error(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func main(values: [Buffer<2>; 1]) -> i32 { \
           let mut total = 0; \
           for Buffer { data: [0, _] } in values { total += 1; } \
           total \
         }",
        "E3034",
        "does not match every element",
    );
}

#[test]
fn integer_domains_are_exact_for_all_widths() {
    let (_, _, _) = check_clean(
        "func main(value: i128) -> i32 { \
           match value { \
             -170141183460469231731687303715884105728..=-1 => 1, \
             0..=170141183460469231731687303715884105727 => 2, \
           } \
         }",
    );
    let (_, _, _) = check_clean(
        "func main(value: u128) -> i32 { \
           match value { 0..=340282366920938463463374607431768211455 => 1 } \
         }",
    );
    let (_, _, _) = check_clean(
        "func main(value: i8) -> i32 { \
           match value { -128..=-1 => 1, 0..=127 => 2 } \
         }",
    );
    let (_, _, _) = check_clean("func main(value: u8) -> i32 { match value { 0..=255 => 1 } }");
    let (_, _, _) = check_clean(
        "func main(value: i16) -> i32 { \
           match value { -32768..=-1 => 1, 0..=32767 => 2 } \
         }",
    );
    let (_, _, _) = check_clean("func main(value: u16) -> i32 { match value { 0..=65535 => 1 } }");
    let (_, _, _) = check_clean(
        "func main(value: i64) -> i32 { \
           match value { \
             -9223372036854775808..=-1 => 1, \
             0..=9223372036854775807 => 2, \
           } \
         }",
    );
    let (_, _, _) = check_clean(
        "func main(value: u64) -> i32 { \
           match value { 0..=18446744073709551615 => 1 } \
         }",
    );

    expect_error(
        "func main(value: i8) -> i32 { \
           match value { -128..=-1 => 1, 1..=127 => 2 } \
         }",
        "E3032",
        "the value `0` is not covered",
    );
    expect_error(
        "func main(value: i8) -> i32 { \
           match value { \
             -128..=-1 => 1, \
             -128..=-1 => 2, \
             0..=127 => 3, \
           } \
         }",
        "E3033",
        "unreachable",
    );
    let (_, _, _) = check_clean(
        "func main(value: i32) -> i32 { \
           match value { 0..=1 => 1, 1..=2 => 2, _ => 0 } \
         }",
    );
}

#[test]
fn pointer_width_domains_match_the_target() {
    let unsigned = "func main(value: usize) -> i32 { \
         match value { 0..=4294967295 => 1 } \
       }";
    let (wide32, _, _) = check_with_width(unsigned, 32);
    wide32.assert_clean();
    let narrow64 = Fixture::new(unsigned);
    let _ = narrow64.check(64);
    narrow64.expect("E3032", "4294967296");

    let unsigned64 = "func main(value: usize) -> i32 { \
         match value { 0..=18446744073709551615 => 1 } \
       }";
    let (wide64, _, _) = check_with_width(unsigned64, 64);
    wide64.assert_clean();
    let (fixture32, _, _) = check_errors_with_width(unsigned64, 32);
    fixture32.expect("E3032", "non-exhaustive match");

    let signed = "func main(value: isize) -> i32 { \
         match value { -2147483648..=-1 => 1, 0..=2147483647 => 2 } \
       }";
    let (signed32, _, _) = check_with_width(signed, 32);
    signed32.assert_clean();
    let signed64 = Fixture::new(signed);
    let _ = signed64.check(64);
    signed64.expect("E3032", "2147483649");

    let signed_wide = "func main(value: isize) -> i32 { \
         match value { \
           -9223372036854775808..=-1 => 1, \
           0..=9223372036854775807 => 2, \
         } \
       }";
    let (wide, _, _) = check_with_width(signed_wide, 64);
    wide.assert_clean();
}

#[test]
fn char_ranges_exclude_surrogates_and_render_valid_witnesses() {
    let (_, _, _) = check_clean(
        r#"func main(letter: char) -> i32 {
             match letter {
               '\u{0}'..='\u{d7ff}' => 1,
               '\u{e000}'..='\u{10ffff}' => 2,
             }
           }"#,
    );
    let (_, _, _) = check_clean(
        r#"func main(letter: char) -> i32 {
             match letter { '\u{0}'..='\u{10ffff}' => 1 }
           }"#,
    );
    let (_, _, _) = check_clean(
        r#"func main(letter: char) -> i32 {
             match letter {
               '\u{d7ff}'..='\u{e000}' => 1,
               '\u{0}'..='\u{d7fe}' => 2,
               '\u{e001}'..='\u{10ffff}' => 3,
             }
           }"#,
    );

    let fixture = expect_error(
        r#"func main(letter: char) -> i32 {
             match letter {
               '\u{0}'..='\u{d7ff}' => 1,
               '\u{e001}'..='\u{10ffff}' => 2,
             }
           }"#,
        "E3032",
        "\\u{e000}",
    );
    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages.iter().all(|message| !message.contains("\\u{fffd}")
            && !message.contains("d800")
            && !message.contains("dfff")),
        "witnesses must not mention replacement characters or surrogates: {messages:?}"
    );

    let missing_high = expect_error(
        r#"func main(letter: char) -> i32 {
             match letter { '\u{0}'..='\u{d7ff}' => 1 }
           }"#,
        "E3032",
        "\\u{e000}",
    );
    assert!(
        missing_high
            .diagnostics()
            .iter()
            .all(|diagnostic| !diagnostic.message().contains("\\u{fffd}")),
        "the missing segment has a valid character witness"
    );
}

#[test]
fn large_nested_or_patterns_have_no_cartesian_limit() {
    let tuple_type = format!("({})", vec!["i32"; 17].join(", "));
    let pattern = format!("({})", vec!["(0 | 1)"; 17].join(", "));
    let source = format!(
        "func main(value: {tuple_type}) -> i32 {{ match value {{ {pattern} => 1, _ => 0 }} }}"
    );
    let (_, _, _) = check_clean(&source);

    expect_error(
        "func main(value: i32) -> i32 { \
           match value { 0 | 1 => 1, 1 => 2, _ => 0 } \
         }",
        "E3033",
        "unreachable",
    );
}

#[test]
fn empty_matches_are_accepted_only_for_uninhabited_types() {
    let (_, _, _) = check_clean(
        "enum Empty {} \
         func reject(value: Empty) -> i32 { match value {} } \
         func main() -> i32 { 42 }",
    );
    let (_, _, _) = check_clean(
        "func reject() -> i32 { match panic(\"never\") {} } \
         func main() -> i32 { 42 }",
    );

    let inhabited = expect_error(
        "func main() -> i32 { match 1 {} }",
        "E3032",
        "non-exhaustive match",
    );
    assert!(
        inhabited
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("not covered")),
        "an empty match on an inhabited type names an uncovered value"
    );
    let _ = expect_error(
        "enum Mode { On, Off } func main() -> i32 { match Mode::On {} }",
        "E3032",
        "Mode::On",
    );
    let _ = expect_error("func main() -> i32 { match true {} }", "E3032", "false");
}

#[test]
fn duplicate_and_unreachable_arms_cover_each_constructor_kind() {
    let cases = [
        (
            "func main(value: bool) -> i32 { \
               match value { true => 1, true => 2, _ => 0 } \
             }",
            "unreachable",
        ),
        (
            "func main(value: f64) -> i32 { \
               match value { 1.0 => 1, 1.0 => 2, _ => 0 } \
             }",
            "unreachable",
        ),
        (
            r#"func main(value: char) -> i32 {
                 match value { 'a'..='z' => 1, 'm' => 2, _ => 0 }
               }"#,
            "unreachable",
        ),
        (
            "struct Wrapper { value: i32 } \
             func main(value: Wrapper) -> i32 { \
               match value { \
                 Wrapper { value: _ } => 1, \
                 Wrapper { value: 0 } => 2, \
               } \
             }",
            "unreachable",
        ),
        (
            "func main(value: (bool, i32)) -> i32 { \
               match value { (_, _) => 1, (true, 0) => 2 } \
             }",
            "unreachable",
        ),
        (
            "func main(value: [i32; 2]) -> i32 { \
               match value { [_, _] => 1, [1, 2] => 2 } \
             }",
            "unreachable",
        ),
        (
            "enum Mode { On, Off } \
             func main(value: bool) -> i32 { \
               match value { true => 1, false => 2, true => 3 } \
             }",
            "unreachable",
        ),
    ];
    for (source, fragment) in cases {
        let _ = expect_error(source, "E3033", fragment);
    }

    let (_, _, _) = check_clean(
        "func main(value: i32) -> i32 { \
           match value { 0 if true => 1, 0 => 2, _ => 0 } \
         }",
    );
}

#[test]
fn a_wildcard_cover_for_an_instantiated_type_stops_before_expanding_its_fields() {
    let fields = vec!["bool"; 24].join(", ");
    let clean = format!(
        "struct Wide<T> {{ value: T }} \
         func main(value: Wide<({fields})>) -> i32 {{ \
           match value {{ Wide {{ value: _ }} => 1 }} \
         }}"
    );
    let (_, _, _) = check_clean(&clean);

    let unreachable = format!(
        "struct Wide<T> {{ value: T }} \
         func main(value: Wide<({fields})>) -> i32 {{ \
           match value {{ Wide {{ value: _ }} => 1, _ => 2 }} \
         }}"
    );
    let _ = expect_error(&unreachable, "E3033", "unreachable");
}
