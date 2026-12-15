//! Canonical token printing and lexer round-trips.

use super::support::Fixture;

/// Prints `source`'s tokens, lexes the printed text again, and returns both.
fn round_trip(fixture: &Fixture, source: &str) -> (Vec<String>, Vec<String>, String) {
    let tokens = fixture.tokens(source);
    let printed = fixture.printed(&tokens);
    let relexed = fixture.tokens(&printed);
    (
        fixture.spellings(&tokens),
        fixture.spellings(&relexed),
        printed,
    )
}

#[test]
fn tokens_round_trip_through_the_printer() {
    let fixture = Fixture::new();
    let (original, relexed, printed) = round_trip(&fixture, "func f ( a : i32 ) -> i32 { a + 1 }");
    assert_eq!(original, relexed, "printed text relexes to the same tokens");
    assert!(printed.contains("func"));
}

#[test]
fn renders_keywords_identifiers_and_punctuation() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("if a :: b . c");
    let printed = fixture.printed(&tokens);
    assert!(printed.contains("if"));
    assert!(printed.contains("a :: b"));
    assert!(printed.contains(". c"));
}

#[test]
fn renders_string_and_char_escapes() {
    let fixture = Fixture::new();
    let source = "\"a\\nb\" '\\n'";
    let (original, relexed, printed) = round_trip(&fixture, source);
    assert_eq!(original, relexed);
    assert!(printed.contains("\\n"));
}

#[test]
fn renders_lifetimes_with_their_names() {
    let fixture = Fixture::new();
    let source = "func pick<'a, 'b>(left: *'a i32, right: *'b i32) -> *'a i32 { left }";
    let (original, relexed, printed) = round_trip(&fixture, source);
    assert_eq!(
        original, relexed,
        "printed lifetimes relex to the same names"
    );
    assert!(
        printed.contains("'a"),
        "the first region is printed: {printed}"
    );
    assert!(
        printed.contains("'b"),
        "the second region is printed: {printed}"
    );
    assert!(
        !printed.contains('?'),
        "a lifetime is not printed as an unknown token: {printed}"
    );
}

#[test]
fn renders_numeric_suffixes() {
    let fixture = Fixture::new();
    let (original, relexed, _) = round_trip(&fixture, "1u8 2.5f32 0xFF 0b1010");
    assert_eq!(original, relexed);
    assert_eq!(original, vec!["1u8", "2.5f32", "0xff", "0b1010"]);
}

#[test]
fn preserves_group_delimiters() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("( a ) [ b ] { c }");
    let printed = fixture.printed(&tokens);
    for delimiter in ["(", ")", "[", "]", "{", "}"] {
        assert!(
            printed.contains(delimiter),
            "missing {delimiter} in {printed}"
        );
    }
}

#[test]
fn a_lexed_source_file_relexes_to_the_same_tokens() {
    let fixture = Fixture::new();
    let source = "func main ( ) { let x = [ 1 , 2 , 3 ] ; x }";
    let (original, relexed, _) = round_trip(&fixture, source);
    assert_eq!(original, relexed);
    assert!(original.len() > 10);
}

#[test]
fn nested_groups_are_indented_deterministically() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("( ( a ) )");
    let first = fixture.printed(&tokens);
    let second = fixture.printed(&tokens);
    assert_eq!(first, second, "the printer is deterministic");
    let lines: Vec<&str> = first.lines().collect();
    assert!(lines.len() > 3, "a nested group spans several lines");
    assert!(lines.iter().any(|line| line.starts_with("    ")));
}

#[test]
fn the_printer_never_panics_on_arbitrary_trees() {
    let fixture = Fixture::new();
    let sources = [
        "",
        "(",
        ")",
        "func",
        "1 . 2",
        "`template`",
        "$",
        "#",
        "{ [ ( ) ] }",
    ];
    for source in sources {
        let tokens = fixture.tokens(source);
        let _ = fixture.printed(&tokens);
        for prefix_len in 0..=tokens.len() {
            let _ = fixture.printed(&tokens[..prefix_len]);
        }
    }
}

#[test]
fn printing_a_large_tree_is_linear_in_tokens() {
    let fixture = Fixture::new();
    let elements = 2_000;
    let small = fixture.tokens(&"a ".repeat(elements));
    let large = fixture.tokens(&"a ".repeat(elements * 2));
    let start = std::time::Instant::now();
    let small_text = fixture.printed(&small);
    let small_time = start.elapsed();
    let start = std::time::Instant::now();
    let large_text = fixture.printed(&large);
    let large_time = start.elapsed();
    assert!(
        large_text.len() > small_text.len(),
        "the larger tree prints more text"
    );
    assert!(
        large_text.len() <= small_text.len() * 3,
        "the printed text grows with the token count, not faster"
    );
    assert!(
        large_time <= small_time * 20 + std::time::Duration::from_millis(50),
        "printing stays linear in tokens: {small_time:?} vs {large_time:?}"
    );
}
