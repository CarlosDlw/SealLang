//! Token and stream operations.

use crate::error::HostError;
use crate::tests::support::{Fixture, boolean, call, integer, lex, printed, text, tokens, word};
use crate::token::{GROUP_TAG, kind_tag};
use crate::value::HostValue;
use seal_lexer::TokenKind;

#[test]
fn length_and_index_agree_with_the_hand_printed_stream() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let source = "func add(a: usize) -> usize { a + 1 }";
    let handles = tokens(&mut kernel, source);
    let stream = lex(&mut kernel, source);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]) as usize,
        handles.len()
    );
    let spelled: Vec<String> = handles
        .iter()
        .map(|token| text(&mut kernel, "token.text", &[HostValue::Usize(*token)]))
        .collect();
    assert_eq!(spelled.first().map(String::as_str), Some("func"));
    assert_eq!(spelled.last().map(String::as_str), Some("}"));
    let first = printed(&mut kernel, stream);
    assert!(first.starts_with("func add"), "{first}");
    let again = lex(&mut kernel, source);
    assert_eq!(
        first,
        printed(&mut kernel, again),
        "printing one stream twice is the same bytes"
    );
}

#[test]
fn a_group_is_one_token_with_delimiters() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let inner = lex(&mut kernel, "a, b");
    let group = word(&mut kernel, "token.group", &[HostValue::Usize(inner)]);
    let group_tokens = tokens_of_stream(&mut kernel, group);
    assert_eq!(group_tokens.len(), 1, "a group is one token");
    let token = group_tokens[0];
    assert_eq!(
        integer(&mut kernel, "token.kind", &[HostValue::Usize(token)]),
        GROUP_TAG
    );
    let rendered = printed(&mut kernel, group);
    assert!(
        rendered.starts_with('(') && rendered.ends_with(')'),
        "the delimiters are part of the group: {rendered}"
    );
    assert!(
        rendered.contains('a') && rendered.contains(',') && rendered.contains('b'),
        "the content is inside the delimiters: {rendered}"
    );
    assert_eq!(
        text(&mut kernel, "token.text", &[HostValue::Usize(token)]),
        "a, b",
        "the token's own text is the content it covers"
    );
}

#[test]
fn a_slice_outside_the_stream_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a + b");
    let error = call(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(2),
            HostValue::Usize(9),
        ],
    )
    .expect_err("past the end");
    assert!(matches!(error, HostError::Invalid { .. }));
    let error = call(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(2),
            HostValue::Usize(1),
        ],
    )
    .expect_err("end before start");
    assert_eq!(error.code().code(), "E2328");
    let slice = word(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(1),
            HostValue::Usize(2),
        ],
    );
    assert_eq!(printed(&mut kernel, slice), "+");
}

#[test]
fn concatenation_preserves_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let left = lex(&mut kernel, "a +");
    let right = lex(&mut kernel, "b");
    let joined = word(
        &mut kernel,
        "token.concat",
        &[HostValue::Usize(left), HostValue::Usize(right)],
    );
    assert_eq!(printed(&mut kernel, joined), "a + b");
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(joined)]),
        3
    );
}

#[test]
fn printing_round_trips_a_stream() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    for source in [
        "a + b",
        "func f(x: usize) -> usize { x }",
        "let text = \"a b\";",
        "@supermacro",
        "(a, b) [c] {d}",
    ] {
        let stream = lex(&mut kernel, source);
        let rendered = text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]);
        // The printed text lexes back to the same tokens and kinds, which is what
        // makes the printer usable as an emitter; the whitespace is the
        // printer's, so it is not compared with the source as typed.
        let again = lex(&mut kernel, &rendered);
        let first = tokens_of_stream(&mut kernel, stream);
        let second = tokens_of_stream(&mut kernel, again);
        assert_eq!(first.len(), second.len(), "`{source}` keeps its length");
        for (left, right) in first.iter().zip(&second) {
            assert_eq!(
                text(&mut kernel, "token.text", &[HostValue::Usize(*left)]),
                text(&mut kernel, "token.text", &[HostValue::Usize(*right)]),
                "`{source}` keeps its spelling"
            );
        }
        assert_eq!(
            rendered,
            text(&mut kernel, "token.to_text", &[HostValue::Usize(again)]),
            "`{source}` prints the same bytes twice"
        );
    }
}

#[test]
fn a_stream_answers_whether_its_delimiters_are_balanced() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    for (source, expected) in [
        ("a + b", true),
        ("()", true),
        ("f(a, [b])", true),
        ("(", false),
        (")", false),
        (")(", false),
        ("(]", false),
    ] {
        let stream = lex(&mut kernel, source);
        assert_eq!(
            boolean(&mut kernel, "token.balanced", &[HostValue::Usize(stream)]),
            expected,
            "`{source}` answers for its own delimiters"
        );
    }
    // A group is flattened into its open token, its content, and its close token,
    // so a group whose content is unbalanced is unbalanced too.
    let inner = lex(&mut kernel, "a + b");
    let balanced = word(&mut kernel, "token.group", &[HostValue::Usize(inner)]);
    assert!(boolean(
        &mut kernel,
        "token.balanced",
        &[HostValue::Usize(balanced)]
    ));
    let inner = lex(&mut kernel, "(");
    let unbalanced = word(&mut kernel, "token.group", &[HostValue::Usize(inner)]);
    assert!(!boolean(
        &mut kernel,
        "token.balanced",
        &[HostValue::Usize(unbalanced)]
    ));
}

#[test]
fn kind_of_every_token_kind_is_exposed() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    for kind in [
        TokenKind::Func,
        TokenKind::Struct,
        TokenKind::Enum,
        TokenKind::Impl,
        TokenKind::Trait,
        TokenKind::Let,
        TokenKind::While,
        TokenKind::Return,
        TokenKind::True,
        TokenKind::False,
        TokenKind::LParen,
        TokenKind::RParen,
        TokenKind::Comma,
        TokenKind::Semicolon,
        TokenKind::Colon,
        TokenKind::ColonColon,
        TokenKind::Arrow,
        TokenKind::FatArrow,
        TokenKind::PlusEq,
        TokenKind::ShlEq,
        TokenKind::At,
    ] {
        let source = crate::tests::support::spelling(kind);
        let handle = tokens(&mut kernel, source);
        assert_eq!(handle.len(), 1, "`{source}` lexes to one token");
        assert_eq!(
            integer(&mut kernel, "token.kind", &[HostValue::Usize(handle[0])]),
            kind_tag(kind),
            "`{source}` reports its own tag"
        );
    }
    // An identifier and a literal have their own tags, and neither is the group
    // tag or the tag of the other.
    let name = tokens(&mut kernel, "name");
    let literal = tokens(&mut kernel, "1");
    let name = integer(&mut kernel, "token.kind", &[HostValue::Usize(name[0])]);
    let literal = integer(&mut kernel, "token.kind", &[HostValue::Usize(literal[0])]);
    assert_ne!(name, literal);
    assert_ne!(name, GROUP_TAG);
    assert_ne!(literal, GROUP_TAG);
}

#[test]
fn zero_length_stream_is_valid() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let empty = word(&mut kernel, "token.empty", &[]);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(empty)]),
        0
    );
    assert!(crate::tests::support::boolean(
        &mut kernel,
        "token.is_empty",
        &[HostValue::Usize(empty)]
    ));
    assert_eq!(printed(&mut kernel, empty), "");
    let slice = word(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(empty),
            HostValue::Usize(0),
            HostValue::Usize(0),
        ],
    );
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(slice)]),
        0
    );
    let grouped = word(&mut kernel, "token.group", &[HostValue::Usize(empty)]);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(grouped)]),
        1
    );
    let rendered = printed(&mut kernel, grouped);
    assert!(
        rendered.starts_with('(') && rendered.ends_with(')'),
        "an empty group keeps its delimiters: {rendered}"
    );
}

#[test]
fn a_stream_nested_past_the_limit_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // Nesting is what a macro builds when it groups its own output, and the
    // printer recurses once per level, so the bound has to be enforced here.
    let nest = |kernel: &mut crate::kernel::Kernel<'_>, levels: u32| {
        let mut stream = word(kernel, "token.empty", &[]);
        for _ in 0..levels {
            stream = word(kernel, "token.group", &[HostValue::Usize(stream)]);
        }
        stream
    };
    let allowed = nest(&mut kernel, crate::MAX_GROUP_DEPTH);
    assert!(printed(&mut kernel, allowed).starts_with('('));
    let too_deep = nest(&mut kernel, crate::MAX_GROUP_DEPTH + 1);
    let error = call(&mut kernel, "token.to_text", &[HostValue::Usize(too_deep)])
        .expect_err("the printer does not recurse past the limit");
    assert!(matches!(error, HostError::Invalid { .. }));
    assert_eq!(error.code().code(), "E2328");
}

/// Returns the token words of a stream.
fn tokens_of_stream(kernel: &mut crate::kernel::Kernel<'_>, stream: u64) -> Vec<u64> {
    let length = integer(kernel, "token.len", &[HostValue::Usize(stream)]);
    (0..length)
        .map(|index| {
            word(
                kernel,
                "token.at",
                &[HostValue::Usize(stream), HostValue::Usize(index)],
            )
        })
        .collect()
}
